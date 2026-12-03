import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherLookinTesting
@testable import TetherLookin

/// `LookinClient` against a LookinServer stand-in on a loopback port.
@Suite(.serialized) struct ClientTests {
    static let udid = "2C3B1E2A-0D1F-4B6E-9A8C-1234567890AB"
    let device = LookinDevice.simulator(Self.udid)

    /// A server answering like LookinServer 1.2.8 in a foreground app.
    static func standard(version: Int = 7, background: Bool = false) -> @Sendable (ReceivedRequest) -> Reply {
        { request in
            let respond = { (data: Any?) in Reply.respond(Payload.response(data, version: version, background: background)) }
            switch request.type {
            case 200: return respond(nil)
            case 201:
                let images = request.data["needImages"]?.bool == true
                return respond(Payload.appInfo(screenshot: images ? Payload.png : nil))
            case 202: return respond(Payload.hierarchy())
            case 210:
                return request.data.int64 == 31
                    ? respond(Payload.attributeGroups())
                    : .respond(Payload.response(nil, error: Payload.error(-500, "not found")))
            case 205:
                let task = request.data.array?.first
                let key = task?["taskType"]?.int64 == 1 ? "soloScreenshot" : "groupScreenshot"
                return respond([DetailArchive([("displayItemOid", task?["oid"]?.int64.map { Int($0) }), (key, Payload.png)])])
            case 206:
                switch request.data["text"]?.string {
                case "text": return respond(["description": "Hello"] as NSDictionary)
                case "accessibilityIdentifier": return respond(["description": "title"] as NSDictionary)
                default: return .respond(Payload.response(nil, error: Payload.error(-1, "no such method")))
                }
            case 204: return respond(DetailArchive([("displayItemOid", 31), ("hiddenValue", true), ("attributesGroupList", Payload.attributeGroups())]))
            default: return .respond(Payload.response(nil, error: Payload.error(-400, "unknown request")))
            }
        }
    }

    func client(port: UInt16, timeout: Duration = .seconds(2)) -> LookinClient {
        LookinClient(
            configuration: .init(connectTimeout: .seconds(1), requestTimeout: timeout, imageTimeout: timeout),
            scanner: FixedScanner(listeners: [
                LookinListener(
                    port: port, processID: 1, executablePath: "/x/Fixture.app/Fixture", simulatorUDID: Self.udid,
                    bundleIdentifier: "dev.tether.fixture", bundleName: "Fixture"),
                // Another simulator's app: never contacted.
                LookinListener(port: 1, processID: 2, executablePath: "/y", simulatorUDID: "OTHER"),
            ]))
    }

    func withServer<T>(
        _ handler: @escaping @Sendable (ReceivedRequest) -> Reply = standard(),
        _ body: (FakeLookinServer, UInt16) async throws -> T
    ) async throws -> T {
        let server = try FakeLookinServer(handler: handler)
        let port = try await server.start()
        defer { server.stop() }
        return try await body(server, port)
    }

    @Test func discoversAppsOnTheSimulatorOnly() async throws {
        try await withServer { server, port in
            let apps = try await client(port: port).apps(on: device)
            #expect(apps.count == 1)
            let app = try #require(apps.first)
            #expect(app.port == port)
            #expect(app.bundleIdentifier == "dev.tether.fixture")
            #expect(app.serverVersion == "1.2.8")
            #expect(app.screenSize == CGSize(width: 402, height: 874))
            #expect(app.deviceDescription == "iPhone 17")
            #expect(server.requests.map(\.type) == [200, 201])
        }
    }

    @Test func readsHierarchyAttributesImagesAndProperties() async throws {
        try await withServer { server, port in
            let client = client(port: port)
            let app = try await client.app("dev.tether.fixture", on: device)
            let hierarchy = try await client.hierarchy(of: app)
            #expect(hierarchy.flattened().count == 4)
            #expect(hierarchy.app.name == "Fixture")

            let groups = try await client.attributes(of: app, layerOID: 31)
            #expect(LookinAttributeGroup.attributes(in: groups).count == 5)

            let solo = try await client.image(of: app, layerOID: 31, scope: .layerOnly)
            #expect(solo.pixelWidth == 2)
            let group = try await client.image(of: app, layerOID: 31, scope: .withSublayers)
            #expect(group.pixelHeight == 3)
            let screen = try await client.screenshot(of: app)
            #expect(screen.png == Payload.png)

            let values = try await client.read(
                [
                    .init(oid: 30, property: .text), .init(oid: 30, property: .accessibilityIdentifier),
                    .init(oid: 30, property: .placeholder),
                ], in: app)
            #expect(values == ["Hello", "title", nil])

            let images = await client.layerImages(of: app, nodes: hierarchy.flattened().map(\.node))
            #expect(images.count == 4)
            // One connection served everything.
            #expect(server.requests.count >= 10)
        }
    }

    @Test func modifiesAttributes() async throws {
        try await withServer { server, port in
            let client = client(port: port)
            let app = try await client.app("dev.tether.fixture", on: device)
            let result = try await client.modify(
                LookinModification(targetOID: 31, setter: "setHidden:", type: .bool, value: .bool(true)), in: app)
            #expect(result.isHidden == true)
            #expect(!result.attributes.isEmpty)
            let request = try #require(server.requests.last)
            #expect(request.type == 204)
            #expect(request.data.object?.className == "LookinAttributeModification")
            #expect(request.data["setterSelector"]?.string == "setHidden:")
            #expect(request.data["targetOid"]?.int64 == 31)
            #expect(request.data["attrType"]?.int64 == 14)
            #expect(request.data["value"]?.bool == true)
        }
    }

    @Test func reportsMissingObjects() async throws {
        try await withServer { _, port in
            let client = client(port: port)
            let app = try await client.app("dev.tether.fixture", on: device)
            await #expect(throws: LookinError.objectNotFound(99)) { try await client.attributes(of: app, layerOID: 99) }
        }
    }

    @Test func reportsVersionMismatch() async throws {
        try await withServer(Self.standard(version: 8)) { server, port in
            let client = client(port: port)
            let app = try await client.app("dev.tether.fixture", on: device)
            #expect(app.protocolVersion == 8)
            // The app info is not asked of a server this client cannot read.
            #expect(server.requests.map(\.type) == [200])
            await #expect(throws: LookinError.versionMismatch(server: 8, supported: 7...7)) {
                try await client.hierarchy(of: app)
            }
            #expect(LookinError.versionMismatch(server: 8, supported: 7...7).localizedDescription.contains("newer"))
        }
    }

    @Test func reportsBackgroundApps() async throws {
        try await withServer(Self.standard(background: true)) { _, port in
            let client = client(port: port)
            let app = try await client.app("dev.tether.fixture", on: device)
            #expect(app.isInBackground)
            await #expect(throws: LookinError.appInBackground("Fixture")) { try await client.hierarchy(of: app) }
        }
    }

    @Test func timesOut() async throws {
        let handler: @Sendable (ReceivedRequest) -> Reply = { request in
            request.type == 202 ? .ignore : Self.standard()(request)
        }
        try await withServer(handler) { _, port in
            let client = client(port: port, timeout: .milliseconds(300))
            let app = try await client.app("dev.tether.fixture", on: device)
            await #expect(throws: LookinError.timedOut("the hierarchy request")) { try await client.hierarchy(of: app) }
            // The next call reconnects.
            #expect(try await client.attributes(of: app, layerOID: 31).count == 3)
        }
    }

    @Test func reconnectsAfterTheServerClosesTheConnection() async throws {
        let closed = ConnectionsClosed()
        let handler: @Sendable (ReceivedRequest) -> Reply = { request in
            if request.type == 202, closed.first() { return .close }
            return Self.standard()(request)
        }
        try await withServer(handler) { server, port in
            let client = client(port: port)
            let app = try await client.app("dev.tether.fixture", on: device)
            // The dropped request is sent again once, on a new connection.
            #expect(try await client.hierarchy(of: app).windows.count == 1)
            #expect(server.requests.filter { $0.type == 202 }.count == 2)
        }
    }

    @Test func reportsNoServer() async throws {
        let server = try FakeLookinServer(handler: Self.standard())
        let port = try await server.start()
        server.stop()
        let client = client(port: port)
        #expect(try await client.apps(on: device).isEmpty)
        let app = LookinApp(device: device, port: port)
        await #expect {
            try await client.hierarchy(of: app)
        } throws: { error in
            if case LookinError.noServer = error { true } else { false }
        }
    }

    @Test func physicalDevicesNeedAForwarder() async throws {
        let client = LookinClient(scanner: FixedScanner(listeners: []))
        await #expect {
            try await client.apps(on: LookinDevice(id: "00008110-0001", kind: .physical))
        } throws: { error in
            if case LookinError.unsupportedDevice = error { true } else { false }
        }
    }

    @Test func fakeServiceAppliesModifications() async throws {
        let fake = FakeLookinService()
        let app = LookinApp(device: device, port: 47164, bundleIdentifier: "dev.tether.fixture")
        fake.add(app, windows: [LookinViewNode(viewOID: 1, layerOID: 2, className: "UIWindow", frame: .zero)])
        fake.setAttributes([.init(identifier: "vl", sections: [.init(identifier: "vl_v", attributes: [.init(identifier: "vl_v_h", type: .bool, value: .bool(false))])])], layerOID: 2)
        let result = try await fake.modify(.init(targetOID: 2, setter: "setHidden:", type: .bool, value: .bool(true)), in: app)
        #expect(LookinAttributeGroup.attributes(in: result.attributes).first?.value == .bool(true))
        #expect(try await fake.app("dev.tether.fixture", on: device) == app)
        fake.fail(with: .timedOut("x"))
        await #expect(throws: LookinError.timedOut("x")) { try await fake.hierarchy(of: app) }
    }
}

/// True the first time only.
final class ConnectionsClosed: Sendable {
    private let done = Mutex(false)

    func first() -> Bool {
        done.withLock { done in
            defer { done = true }
            return !done
        }
    }
}
