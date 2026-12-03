import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting
import TetherLookin
import TetherLookinTesting

/// The `lookin_*` tools over MCP, through the FFI host bridge, against `FakeLookinService`.
@Suite("Lookin view inspection")
struct LookinTests {
    static let app = LookinApp(
        device: .simulator("FAKE-IPHONE"), port: 47164, processID: 4242, bundleIdentifier: "com.example.Notes",
        name: "Notes Demo", serverVersion: "1.2.8", screenSize: CGSize(width: 402, height: 874), screenScale: 3)

    /// A window with a hosted root view, a label, a hidden view and an empty view.
    static let windows = [
        LookinViewNode(
            viewOID: 1, layerOID: 2, className: "UIWindow", classChain: ["UIWindow", "UIView"],
            frame: CGRect(x: 0, y: 0, width: 402, height: 874), isKeyWindow: true,
            children: [
                LookinViewNode(
                    viewOID: 10, layerOID: 11, className: "UIView", frame: CGRect(x: 0, y: 0, width: 402, height: 874),
                    viewController: LookinObjectReference(oid: 99, className: "NotesViewController"),
                    children: [
                        LookinViewNode(
                            viewOID: 20, layerOID: 21, className: "UILabel", classChain: ["UILabel", "UIView"],
                            frame: CGRect(x: 16, y: 100, width: 200, height: 22),
                            ivarNames: ["NotesViewController._titleLabel"]),
                        LookinViewNode(
                            viewOID: 30, layerOID: 31, className: "UIView",
                            frame: CGRect(x: 0, y: 200, width: 50, height: 50), isHidden: true),
                        LookinViewNode(viewOID: 40, layerOID: 41, className: "UIView", frame: .zero),
                    ]),
            ]),
    ]

    static let labelAttributes = [
        LookinAttributeGroup(
            identifier: "vl", title: "Visibility",
            sections: [
                LookinAttributeSection(
                    identifier: "vl_v",
                    attributes: [
                        LookinAttribute(identifier: "vl_v_h", type: .bool, value: .bool(false)),
                        LookinAttribute(identifier: "vl_v_o", type: .float, value: .number(1)),
                    ])
            ]),
        LookinAttributeGroup(
            identifier: "lb", title: "UILabel",
            sections: [
                LookinAttributeSection(
                    identifier: "lb_t", attributes: [LookinAttribute(identifier: "lb_t_t", type: .string, value: .string("Notes"))])
            ]),
    ]

    private func fixture(
        approvals: [ScriptedApprovals.Answer] = [.decide(.deny)], app: LookinApp = Self.app
    ) -> (Fixture, FakeLookinService) {
        let lookin = FakeLookinService()
        lookin.add(app, windows: Self.windows)
        lookin.setAttributes(Self.labelAttributes, layerOID: 21)
        lookin.setProperty(.text, of: 20, to: "Notes")
        lookin.setImage(
            LookinImage(png: FakeLookinService.samplePNG, pixelWidth: 1, pixelHeight: 1), layerOID: 21)
        lookin.setScreenshot(LookinImage(png: FakeLookinService.samplePNG, pixelWidth: 1, pixelHeight: 1))
        let fixture = Fixture(approvals: approvals) { $0.lookin = lookin }
        return (fixture, lookin)
    }

    @Test func theToolsAreOfferedOnlyWithALookinService() async throws {
        let plain = Fixture()
        let without = try await plain.started()
        defer { without.close() }
        let plainNames = (try await without.request("tools/list")["tools"]?.array ?? []).compactMap { $0["name"]?.string }
        #expect(!plainNames.contains { $0.hasPrefix("lookin_") })

        let (fixture, _) = fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let names = (try await client.request("tools/list")["tools"]?.array ?? []).compactMap { $0["name"]?.string }
        #expect(names.count == plainNames.count + 6)
        for name in [
            "lookin_status", "lookin_hierarchy", "lookin_view_attributes", "lookin_view_image", "lookin_find_views",
            "lookin_modify_view",
        ] {
            #expect(names.contains(name), "missing \(name)")
        }
    }

    @Test func statusAndHierarchyCrossTheBridge() async throws {
        let (fixture, _) = fixture()
        let client = try await fixture.started()
        defer { client.close() }

        let status = try await client.call("lookin_status", ["device": "FAKE-IPHONE"])
        #expect(!status.isError, "\(status.text)")
        #expect(status.text.contains("Notes Demo"), "\(status.text)")
        #expect(status.text.contains("com.example.Notes"), "\(status.text)")
        #expect(status.text.contains("1.2.8"), "\(status.text)")

        let tree = try await client.call("lookin_hierarchy", ["device": "FAKE-IPHONE", "include_hidden": true])
        #expect(!tree.isError, "\(tree.text)")
        let lines = tree.text.split(separator: "\n").map(String.init)
        // Parents come before children and children are indented under them.
        let window = try #require(lines.firstIndex { $0.contains("#1 UIWindow") })
        let label = try #require(lines.firstIndex { $0.contains("#20 UILabel") })
        #expect(window < label)
        #expect(lines[label].prefix { $0 == " " }.count > lines[window].prefix { $0 == " " }.count)
        #expect(tree.text.contains("NotesViewController"), "\(tree.text)")
        #expect(tree.text.contains("_titleLabel"), "\(tree.text)")
        #expect(tree.text.contains("#30"), "\(tree.text)")
    }

    @Test func attributesImagesAndFind() async throws {
        let (fixture, lookin) = fixture()
        let client = try await fixture.started()
        defer { client.close() }

        let attributes = try await client.call("lookin_view_attributes", ["device": "FAKE-IPHONE", "id": 20])
        #expect(!attributes.isError, "\(attributes.text)")
        #expect(attributes.text.contains("Notes"), "\(attributes.text)")
        #expect(lookin.calls.contains(.init("attributes", oid: 21)))

        let image = try await client.call("lookin_view_image", ["device": "FAKE-IPHONE", "id": 20])
        #expect(!image.isError, "\(image.text)")
        #expect(image.images == [FakeLookinService.samplePNG])

        let screen = try await client.call("lookin_view_image", ["device": "FAKE-IPHONE"])
        #expect(screen.images == [FakeLookinService.samplePNG])

        let found = try await client.call("lookin_find_views", ["device": "FAKE-IPHONE", "text": "notes"])
        #expect(!found.isError, "\(found.text)")
        #expect(found.text.contains("#20 UILabel"), "\(found.text)")

        let empty = try await client.call("lookin_find_views", ["device": "FAKE-IPHONE", "zero_size": true])
        #expect(empty.text.contains("#40"), "\(empty.text)")
        #expect(!empty.text.contains("#20 "), "\(empty.text)")
    }

    @Test func modifyAsksTheUserFirst() async throws {
        let (fixture, lookin) = fixture(approvals: [.decide(.deny), .decide(.allowOnce)])
        let client = try await fixture.started()
        defer { client.close() }
        let arguments: JSON = ["device": "FAKE-IPHONE", "id": 20, "attribute": "text", "value": "Changed"]

        let denied = try await client.call("lookin_modify_view", arguments)
        #expect(denied.isError)
        #expect(lookin.modifications.isEmpty)

        let changed = try await client.call("lookin_modify_view", arguments)
        #expect(!changed.isError, "\(changed.text)")
        let modification = try #require(lookin.modifications.first)
        #expect(modification.targetOID == 20)
        #expect(modification.setter == "setText:")
        #expect(modification.type == .string)
        #expect(modification.value == .string("Changed"))
        #expect(changed.text.contains("Changed"), "\(changed.text)")

        let request = try #require(fixture.approvals.requests.first)
        #expect(request.tool == "lookin_modify_view")
        #expect(request.deviceID == "FAKE-IPHONE")
        #expect(request.title.contains("text"), "\(request.title)")
    }

    @Test func serviceErrorsReachTheAgent() async throws {
        var background = Self.app
        background.isInBackground = true
        let (fixture, lookin) = fixture(app: background)
        let client = try await fixture.started()
        defer { client.close() }

        let inBackground = try await client.call("lookin_hierarchy", ["device": "FAKE-IPHONE"])
        #expect(inBackground.isError)
        #expect(inBackground.text.lowercased().contains("background"), "\(inBackground.text)")

        lookin.fail(with: .noServer(device: "FAKE-IPHONE"))
        let none = try await client.call("lookin_hierarchy", ["device": "FAKE-IPHONE"])
        #expect(none.isError)
        #expect(none.text.contains("LookinServer"), "\(none.text)")
    }
}

/// The tools against a real app on a real simulator. Opt in with `TETHER_LOOKIN_LIVE_UDID=<udid>`
/// once an app with LookinServer is in the foreground there (`Fixture/live-check.sh` does this).
@Suite("Lookin live", .enabled(if: ProcessInfo.processInfo.environment["TETHER_LOOKIN_LIVE_UDID"] != nil))
struct LookinLiveTests {
    @Test func theToolsWorkAgainstARealApp() async throws {
        let environment = ProcessInfo.processInfo.environment
        let udid = try #require(environment["TETHER_LOOKIN_LIVE_UDID"])
        let bundle = environment["TETHER_LOOKIN_LIVE_BUNDLE_ID"] ?? "dev.tether.LookinFixture"
        let device = DeviceDescriptor(
            id: DeviceID(udid), name: "TetherTest-Lookin", kind: .simulator, platform: .iOS, osVersion: "26",
            modelName: "iPhone", modelIdentifier: "iPhone", state: .booted, backendID: "live")
        let tag = UUID().uuidString.prefix(8).lowercased()
        let folder = URL(filePath: "/tmp/tether-lookin-\(tag)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let approvals = ScriptedApprovals(.allowOnce)
        let lookin = LookinClient()
        let server = TetherAgentServer(
            registry: DeviceRegistry(backends: [FakeBackend(id: "live", devices: [device])]), approvals: approvals,
            handoff: ScriptedHandoff(.done), recording: FakeRecordingService(folder: folder.appending(path: "Rec")),
            socketURL: folder.appending(path: "mcp.sock"), serverVersion: "live",
            options: .init(lookin: lookin))
        try await server.start()
        let client = try MCPTestClient(socket: folder.appending(path: "mcp.sock"))
        do {
            _ = try await client.initialize(name: "live-check")
            try await Self.exercise(client: client, udid: udid, bundle: bundle, approvals: approvals)
        } catch {
            Issue.record(error)
        }
        client.close()
        await server.stop()
        await lookin.disconnectAll()
    }

    static func exercise(client: MCPTestClient, udid: String, bundle: String, approvals: ScriptedApprovals) async throws {

        func call(_ tool: String, _ arguments: [String: JSON]) async throws -> ToolResult {
            var arguments = arguments
            arguments["device"] = .string(udid)
            arguments["bundle_id"] = .string(bundle)
            let result = try await client.call(tool, .object(arguments))
            let images = result.images.map { "<image \($0.count) bytes>" }.joined(separator: " ")
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
            let shown = try encoder.encode(JSON.object(arguments.filter { $0.key != "device" && $0.key != "bundle_id" }))
            print("\n$ \(tool) \(String(decoding: shown, as: UTF8.self))\n\(result.isError ? "ERROR: " : "")\(result.text) \(images)")
            return result
        }

        let status = try await call("lookin_status", [:])
        #expect(!status.isError)
        #expect(status.text.contains(bundle))

        let tree = try await call("lookin_hierarchy", ["max_depth": 12])
        #expect(!tree.isError)
        #expect(tree.text.contains("UIWindow"))

        let found = try await call("lookin_find_views", ["accessibility": "fixture.title"])
        #expect(!found.isError)
        let id = try #require(Self.firstID(in: found.text), "no view with fixture.title")

        let attributes = try await call("lookin_view_attributes", ["id": .number(Double(id))])
        #expect(!attributes.isError)

        let image = try await call("lookin_view_image", ["id": .number(Double(id))])
        #expect(!image.isError)
        #expect(image.images.first?.starts(with: [0x89, 0x50, 0x4E, 0x47]) == true)

        let screen = try await call("lookin_view_image", [:])
        #expect(screen.images.first?.starts(with: [0x89, 0x50, 0x4E, 0x47]) == true)

        _ = try await call("lookin_find_views", ["hidden": true])
        _ = try await call("lookin_find_views", ["zero_size": true])
        let secure = try await call("lookin_find_views", ["class": "UITextField"])
        #expect(!secure.text.contains("hunter2"), "a secure field's text leaked")

        let modified = try await call(
            "lookin_modify_view", ["id": .number(Double(id)), "attribute": "text", "value": "Changed by Tether"])
        #expect(!modified.isError)
        let after = try await call("lookin_find_views", ["text": "Changed by Tether"])
        #expect(after.text.contains("#\(id) "))
        #expect(approvals.requests.count == 1)
    }

    /// The first `#<id>` in a tool's text.
    static func firstID(in text: String) -> UInt64? {
        guard let match = text.firstMatch(of: /#(\d+)/) else { return nil }
        return UInt64(match.1)
    }
}
