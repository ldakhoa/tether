import CoreGraphics
import Darwin
import Foundation
import Testing

@testable import TetherViewProbe

/// The client against a scripted probe on a real Unix socket.
@Suite("Client over the wire")
struct ClientTests {
    static let hierarchyJSON = """
        {"state":"active","screen":{"width":402,"height":874,"scale":3},"nodeCount":4,"truncated":false,"windows":[
          {"id":1,"layerID":2,"kind":"view","className":"UIWindow","classChain":["UIWindow","UIView","UIResponder","NSObject"],
           "frame":[0,0,402,874],"bounds":[0,0,402,874],"hidden":false,"alpha":1,"clipsToBounds":false,
           "window":{"isKey":true,"level":0,"sceneState":"foregroundActive"},
           "children":[
             {"id":3,"layerID":4,"kind":"view","className":"UIScrollView","frame":[0,0,402,874],"bounds":[0,-76,402,874],
              "clipsToBounds":true,"accessibilityIdentifier":"fixture.scroll","backgroundColor":[1,1,1,1],
              "viewController":{"id":9,"className":"_TtC7Fixture14HomeController","displayName":"HomeController"},
              "children":[
                {"id":5,"layerID":6,"kind":"view","className":"UILabel","frame":[16,16,200,20],"text":"Hello",
                 "accessibilityIdentifier":"fixture.title","transform":[1,0,0,0, 0,1,0,0, 0,0,1,0, 10,0,0,1]},
                {"id":7,"kind":"layer","className":"CAGradientLayer","frame":[16,50,null,20],"hidden":true}
              ]}
           ]}
        ]}
        """

    @Test("Hello: apps lists a probe with what its info file and its hello say")
    func helloAndApps() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder)
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)

        let apps = try await client.apps(on: testDevice)
        let app = try #require(apps.first)
        #expect(apps.count == 1)
        #expect(app.bundleIdentifier == "dev.tether.fixture")
        #expect(app.displayName == "Fixture")
        #expect(app.processID == 4242)
        #expect(app.state == .active)
        #expect(app.screenSize == CGSize(width: 402, height: 874))
        #expect(app.screenScale == 3)
        #expect(app.osVersion == "27.0")
        #expect(app.startedAt == Date(timeIntervalSince1970: 1_000))

        let hello = try #require(probe.requests.first)
        #expect(hello.method == "hello")
        let range = try #require(hello.params["protocol"] as? [String: Int])
        #expect(range == ["min": 1, "max": 1])
        #expect(hello.params["client"] as? String == "tether")
        await client.disconnectAll()
    }

    @Test("The hierarchy decodes into nodes, and requests reuse one connection")
    func hierarchy() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            request.method == "hierarchy" ? [.reply(ScriptedProbe.result(request.id, Self.hierarchyJSON))] : []
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        let app = testApp(probe)

        let hierarchy = try await client.hierarchy(of: app)
        _ = try await client.hierarchy(of: app)
        #expect(probe.acceptedConnections == 1)
        #expect(probe.requests.map(\.method) == ["hello", "hierarchy", "hierarchy"])
        #expect(probe.requests[1].int("maxNodes") == 10000)

        #expect(hierarchy.nodeCount == 4)
        #expect(!hierarchy.isTruncated)
        #expect(hierarchy.app.state == .active)
        let window = try #require(hierarchy.windows.first)
        #expect(window.layerID == 2)
        #expect(window.window == ViewProbeNode.WindowInfo(isKey: true, level: 0, sceneState: "foregroundActive"))
        #expect(window.classChain.contains("UIView"))
        let scroll = try #require(hierarchy.node(accessibilityIdentifier: "fixture.scroll"))
        #expect(scroll.bounds.origin == CGPoint(x: 0, y: -76))
        #expect(scroll.clipsToBounds)
        #expect(scroll.backgroundColor?.hex == "#FFFFFF")
        #expect(scroll.viewController?.name == "HomeController")
        let label = try #require(hierarchy.node(id: 6))  // by layer id
        #expect(label.text == "Hello")
        #expect(label.transform?.affine == CGAffineTransform(translationX: 10, y: 0))
        let gradient = try #require(hierarchy.node(id: 7))
        #expect(gradient.kind == .layer)
        #expect(gradient.layerID == 7)
        #expect(gradient.frame == CGRect(x: 16, y: 50, width: 0, height: 20))  // null reads as 0
        #expect(gradient.isHidden)
        await client.disconnectAll()
    }

    @Test("A layer image arrives as the frame's attachment")
    func layerImage() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let png = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) + Data(repeating: 0x42, count: 300_000)
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            guard request.method == "layerImage" else { return [] }
            return [.reply(ScriptedProbe.result(request.id, #"{"format":"png","width":1110,"height":133,"scale":3}"#), attachment: png)]
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)

        let image = try await client.layerImage(of: testApp(probe), layerID: 74)
        #expect(image.png == png)
        #expect(image.pixelWidth == 1110 && image.pixelHeight == 133 && image.scale == 3)
        let request = try #require(probe.requests.last)
        #expect(request.int("id") == 74)
        #expect(request.int("maxPixels") == 2048)
        await client.disconnectAll()
    }

    @Test("A group image sends the sublayers flag and reads the probe's answer that it drew them")
    func groupImage() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let png = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            guard request.method == "layerImage" else { return [] }
            let drawn = request.params["sublayers"] as? Bool == true ? #","sublayers":true"# : ""
            return [.reply(ScriptedProbe.result(request.id, #"{"format":"png","width":30,"height":12,"scale":3"# + drawn + "}"), attachment: png)]
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        let app = testApp(probe)

        let group = try await client.layerImage(of: app, layerID: 74, sublayers: true)
        #expect(group.includesSublayers)
        #expect(group.png == png && group.pixelWidth == 30)
        let groupRequest = try #require(probe.requests.last)
        #expect(groupRequest.int("id") == 74)
        #expect(groupRequest.params["sublayers"] as? Bool == true)

        // A plain layer image is the request it was before the flag.
        let alone = try await client.layerImage(of: app, layerID: 74)
        #expect(!alone.includesSublayers)
        #expect(probe.requests.last?.params["sublayers"] == nil)
        await client.disconnectAll()
    }

    @Test("A probe from before the flag answers without it: the image is the layer alone")
    func groupImageFromAnOlderProbe() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            guard request.method == "layerImage" else { return [] }
            return [.reply(ScriptedProbe.result(request.id, #"{"format":"png","width":1,"height":1,"scale":3}"#), attachment: Data([1, 2, 3]))]
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)

        let image = try await client.layerImage(of: testApp(probe), layerID: 9, sublayers: true)
        #expect(!image.includesSublayers)
        #expect(probe.requests.last?.params["sublayers"] as? Bool == true)
        await client.disconnectAll()
    }

    @Test("An image result without PNG data is malformed")
    func imageWithoutAttachment() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            request.method == "screenshot" ? [.reply(ScriptedProbe.result(request.id, #"{"width":1,"height":1}"#))] : []
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        await #expect(throws: ViewProbeError.malformedResponse("an image without PNG data")) {
            try await client.screenshot(of: testApp(probe))
        }
        await client.disconnectAll()
    }

    @Test("Responses split into small pieces, with pauses, read back whole")
    func splitResponses() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            switch request.method {
            // Exercise byte boundaries without a scheduler delay per byte during the handshake.
            // The screenshot below still pauses between writes.
            case "hello": [.split(ScriptedProbe.helloResult(request.id), chunk: 1, pauseMilliseconds: 0)]
            case "hierarchy": [.split(ScriptedProbe.result(request.id, Self.hierarchyJSON), chunk: 7, pauseMilliseconds: 0)]
            case "screenshot":
                [.split(ScriptedProbe.result(request.id, #"{"width":2,"height":2,"scale":1}"#), attachment: Data(repeating: 1, count: 5000), chunk: 333)]
            default: []
            }
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        let app = testApp(probe)
        #expect(try await client.hierarchy(of: app).nodeCount == 4)
        #expect(try await client.screenshot(of: app).png.count == 5000)
        await client.disconnectAll()
    }

    @Test("Two frames in one write: an answer nobody waits for is dropped, the other delivered")
    func twoFramesInOneWrite() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        // A late answer to a request that timed out (id 99), then the answer to this one.
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            guard request.method == "hierarchy" else { return [] }
            let both = ProbeFrame(json: ScriptedProbe.result(99, #"{"windows":[{"id":1,"className":"UIWindow","frame":[0,0,1,1]}]}"#)).encoded()
                + ProbeFrame(json: ScriptedProbe.result(request.id, #"{"windows":[],"nodeCount":0}"#)).encoded()
            return [.raw(both)]
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        #expect(try await client.hierarchy(of: testApp(probe)).windows.isEmpty)
        await client.disconnectAll()
    }

    @Test("A frame over the client's limit fails the request and closes the connection")
    func oversizedFrame() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            request.method == "hierarchy" ? [.raw(Data([0x00, 0x10, 0x00, 0x00, 0, 0, 0, 2])), .pause(milliseconds: 500)] : []
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder, maximumFrameLength: 64 * 1024)
        let app = testApp(probe)
        await #expect(throws: ViewProbeError.frameTooLarge(1 << 20, limit: 64 * 1024)) { try await client.hierarchy(of: app) }
        // The next request opens a new connection.
        _ = try? await client.hierarchy(of: app)
        #expect(probe.acceptedConnections == 2)
        await client.disconnectAll()
    }

    @Test("A probe that speaks only newer protocols is refused with both ranges")
    func versionMismatchError() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            request.method == "hello"
                ? [.reply(ScriptedProbe.error(request.id, code: "versionMismatch", message: "Too old.", supported: 2...3)), .close] : []
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        let expected = ViewProbeError.versionMismatch(probe: 2...3, supported: 1...1)
        await #expect(throws: expected) { try await client.hierarchy(of: testApp(probe)) }
        #expect(expected.localizedDescription.contains("Update Tether"))

        // apps(on:) still lists it, with the probe's range, so Tether can say why it cannot read it.
        let app = try #require(try await client.apps(on: testDevice).first)
        #expect(app.probeProtocols == 2...3)
        #expect(app.state == .notResponding)
        await client.disconnectAll()
    }

    @Test("A hello that agrees on a version this client does not speak is a mismatch")
    func versionMismatchResult() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            request.method == "hello" ? [.reply(ScriptedProbe.helloResult(request.id, protocol: 7))] : []
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        await #expect(throws: ViewProbeError.versionMismatch(probe: 1...1, supported: 1...1)) {
            try await client.hierarchy(of: testApp(probe))
        }
        await client.disconnectAll()
    }

    @Test("A request the probe never answers times out; the connection is not reused")
    func timeout() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            request.method == "hierarchy" ? [.pause(milliseconds: 1)] : []  // no answer
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder, requestTimeout: .milliseconds(300))
        let app = testApp(probe)
        let started = ContinuousClock.now
        await #expect(throws: ViewProbeError.timedOut("reading the hierarchy")) { try await client.hierarchy(of: app) }
        #expect(ContinuousClock.now - started < .seconds(3))
        await #expect(throws: ViewProbeError.timedOut("reading the hierarchy")) { try await client.hierarchy(of: app) }
        #expect(probe.acceptedConnections == 2)
        await client.disconnectAll()
    }

    @Test("A timeout from an app whose process has ended says it is no longer running")
    func timeoutOfEndedProcess() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            request.method == "hierarchy" ? [.pause(milliseconds: 1)] : []
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder, requestTimeout: .milliseconds(200)) { _ in false }
        await #expect(throws: ViewProbeError.appNotRunning("Fixture")) { try await client.hierarchy(of: testApp(probe)) }
        await client.disconnectAll()
    }

    @Test("A connection that closes in the middle of a request fails it as disconnected")
    func disconnectMidRequest() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            guard request.method == "hierarchy" else { return [] }
            // Half a frame, then the connection closes.
            let frame = ProbeFrame(json: ScriptedProbe.result(request.id, Self.hierarchyJSON)).encoded()
            return [.raw(frame.prefix(frame.count / 2)), .close]
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        await #expect(throws: ViewProbeError.disconnected) { try await client.hierarchy(of: testApp(probe)) }
        await client.disconnectAll()
    }

    @Test("The probe's error codes become specific errors")
    func errorCodes() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            switch (request.method, request.int("id")) {
            case ("details", 42): [.reply(ScriptedProbe.error(request.id, code: "objectNotFound", message: "No object 42."))]
            case ("details", 43): [.reply(ScriptedProbe.error(request.id, code: "mainThreadBusy", message: "Busy."))]
            case ("details", _): [.reply(ScriptedProbe.error(request.id, code: "internal", message: "It broke."))]
            case ("layerImage", _): [.reply(ScriptedProbe.error(request.id, code: "nothingToDraw", message: "The layer has no area."))]
            default: []
            }
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        let app = testApp(probe)
        await #expect(throws: ViewProbeError.objectNotFound(42)) { try await client.details(of: app, id: 42) }
        await #expect(throws: ViewProbeError.mainThreadBusy("Fixture")) { try await client.details(of: app, id: 43) }
        await #expect(throws: ViewProbeError.probe(code: "internal", message: "It broke.")) { try await client.details(of: app, id: 44) }
        await #expect(throws: ViewProbeError.nothingToDraw("The layer has no area.")) { try await client.layerImage(of: app, layerID: 1) }
        // Errors the probe sends keep the connection open.
        #expect(probe.acceptedConnections == 1)
        await client.disconnectAll()
    }

    @Test("A connection the probe refuses as a whole fails its request")
    func tooManyConnections() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            [.reply(ScriptedProbe.error(0, code: "tooManyConnections", message: "The probe serves at most 4 connections at once.")), .close]
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        await #expect(throws: ViewProbeError.probe(code: "tooManyConnections", message: "The probe serves at most 4 connections at once.")) {
            try await client.hierarchy(of: testApp(probe))
        }
        await client.disconnectAll()
    }

    @Test("Details decode typed properties and constraints")
    func details() async throws {
        let json = """
            {"id":75,"layerID":76,"kind":"view","className":"UILabel","classChain":["UILabel","UIView"],"superviewID":72,
             "groups":[{"title":"Label","properties":[
               {"key":"text","title":"Text","type":"string","value":"Hello"},
               {"key":"enabled","title":"Enabled","type":"bool","value":true},
               {"key":"lines","title":"Lines","type":"number","value":0},
               {"key":"textColor","title":"Color","type":"color","value":[0,0,0,1]},
               {"key":"font","title":"Font","type":"font","value":{"name":".SFUI-Regular","pointSize":17}},
               {"key":"textAlignment","title":"Alignment","type":"enum","value":"natural","raw":4},
               {"key":"frame","title":"Frame","type":"rect","value":[16,12,174.33,20.33]},
               {"key":"center","title":"Center","type":"point","value":[1,2]},
               {"key":"size","title":"Size","type":"size","value":[3,4]},
               {"key":"margins","title":"Margins","type":"insets","value":[8,8,8,8]},
               {"key":"superview","title":"Superview","type":"object","value":{"id":72,"className":"_TtC7Fixture8CardView","displayName":"CardView"}},
               {"key":"subviews","title":"Subviews","type":"objects","value":[]},
               {"key":"shadowPath","title":"Shadow Path","type":"string","value":null},
               {"key":"future","title":"Future","type":"hologram","value":1}
             ]}],
             "layout":{"translatesAutoresizingMaskIntoConstraints":false,"hasAmbiguousLayout":false,
               "intrinsicContentSize":[174.33,null],"contentHugging":{"horizontal":250,"vertical":251},
               "compressionResistance":{"horizontal":750,"vertical":1000},"constraints":[
                 {"id":300,"className":"NSLayoutConstraint","firstItem":{"id":75,"className":"UILabel","kind":"view"},
                  "firstAttribute":"leading","relation":"equal","secondItem":{"id":72,"className":"CardView","kind":"view"},
                  "secondAttribute":"leading","multiplier":1,"constant":16,"priority":1000,"active":true,"axes":["horizontal"],
                  "affectsLayout":true},
                 {"id":301,"className":"NSLayoutConstraint","firstItem":{"id":75,"className":"UILabel","kind":"view"},
                  "firstAttribute":"width","relation":"greaterThanOrEqual","secondItem":null,"secondAttribute":"notAnAttribute",
                  "multiplier":1,"constant":100,"priority":750,"active":true,"identifier":"card.minWidth","axes":["horizontal"],
                  "affectsLayout":false}
               ]}}
            """
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder) { request in
            request.method == "details" ? [.reply(ScriptedProbe.result(request.id, json))] : []
        }
        defer { probe.stop() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        let details = try await client.details(of: testApp(probe), id: 75)
        await client.disconnectAll()

        #expect(details.layerID == 76)
        #expect(details.superviewID == 72)
        #expect(details.property("text")?.value == .string("Hello"))
        #expect(details.property("enabled", in: "Label")?.value == .bool(true))
        #expect(details.property("enabled", in: "View") == nil)
        #expect(details.property("lines")?.value == .number(0))
        #expect(details.property("textColor")?.value.summary == "#000000")
        #expect(details.property("font")?.value == .font(name: ".SFUI-Regular", pointSize: 17))
        #expect(details.property("textAlignment")?.value == .enumeration(name: "natural", rawValue: 4))
        #expect(details.property("frame")?.value.summary == "(16, 12, 174.33, 20.33)")
        #expect(details.property("center")?.value == .point(CGPoint(x: 1, y: 2)))
        #expect(details.property("size")?.value.summary == "3×4")
        #expect(details.property("margins")?.value == .insets(top: 8, left: 8, bottom: 8, right: 8))
        #expect(details.property("superview")?.value.summary == "CardView#72")
        #expect(details.property("subviews")?.value == .objects([]))
        #expect(details.property("shadowPath")?.value == ViewProbeValue.none)
        #expect(details.property("future")?.value == .other("hologram value"))

        let layout = try #require(details.layout)
        #expect(layout.intrinsicWidth == 174.33)
        #expect(layout.intrinsicHeight == nil)
        #expect(layout.contentHugging == ViewProbeAxisPriorities(horizontal: 250, vertical: 251))
        #expect(layout.compressionResistance.vertical == 1000)
        #expect(layout.constraints.map(\.affectsLayout) == [true, false])
        #expect(details.constraintDescriptions == ["self.leading = superview.leading + 16", "self.width >= 100 @750"])
    }

    @Test("A missing socket is an app that is not running; a socket nobody accepts on is not answering")
    func connectFailures() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let client = ViewProbeClient.testing(folder.socketFolder)
        let directory = folder.socketFolder.directory(for: testDevice)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let gone = ViewProbeApp(
            device: testDevice, processID: 11, bundleIdentifier: "dev.tether.fixture", name: "Fixture",
            socketPath: folder.socketFolder.socketPath(for: testDevice, processID: 11))
        await #expect(throws: ViewProbeError.appNotRunning("Fixture")) { try await client.hierarchy(of: gone) }

        // A socket file left bound with nothing listening, as after a crash.
        let stalePath = folder.socketFolder.socketPath(for: testDevice, processID: 12)
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { raw in
            let bytes = Array(stalePath.utf8)
            raw.copyBytes(from: bytes)
            raw[bytes.count] = 0
        }
        _ = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        close(fd)
        var stale = gone
        stale.processID = 12
        stale.socketPath = stalePath
        await #expect(throws: ViewProbeError.appNotResponding("Fixture")) { try await client.hierarchy(of: stale) }
    }
}
