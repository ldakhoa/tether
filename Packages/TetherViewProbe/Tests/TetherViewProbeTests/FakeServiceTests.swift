import CoreGraphics
import Foundation
import Testing

import TetherViewProbe
import TetherViewProbeTesting

@Suite("Fake view probe service")
struct FakeServiceTests {
    @Test("It serves what it was given and records the calls")
    func scripted() async throws {
        let fake = FakeViewProbeService()
        let app = FakeViewProbeService.app(on: testDevice)
        let label = ViewProbeNode(id: 5, className: "UILabel", frame: CGRect(x: 0, y: 0, width: 10, height: 10), text: "Hi")
        fake.add(app, windows: [ViewProbeNode(id: 1, className: "UIWindow", frame: .zero, children: [label])])
        fake.setDetails(ViewProbeDetails(id: 5, className: "UILabel"))

        #expect(try await fake.app("dev.tether.fixture", on: testDevice) == app)
        #expect(try await fake.hierarchy(of: app).node(id: 5)?.text == "Hi")
        #expect(try await fake.details(of: app, id: 5).className == "UILabel")
        await #expect(throws: ViewProbeError.objectNotFound(6)) { try await fake.details(of: app, id: 6) }
        #expect(try await fake.layerImage(of: app, layerID: 5).png == FakeViewProbeService.samplePNG)
        #expect(fake.calls.map(\.name) == ["apps", "hierarchy", "details", "details", "layerImage"])
        #expect(fake.calls.last?.id == 5)
    }

    @Test("Group images: drawn like a current probe, or the layer alone like an older one")
    func groupImages() async throws {
        let fake = FakeViewProbeService()
        let app = FakeViewProbeService.app(on: testDevice)
        fake.add(app)
        let own = ViewProbeImage(png: Data([1]), pixelWidth: 1, pixelHeight: 1)
        let group = ViewProbeImage(png: Data([2]), pixelWidth: 2, pixelHeight: 2)
        fake.setImage(own, layerID: 5)
        fake.setGroupImage(group, layerID: 5)

        let drawn = try await fake.layerImage(of: app, layerID: 5, sublayers: true)
        #expect(drawn.png == group.png && drawn.includesSublayers)
        // Without the flag, the plain layer image.
        #expect(try await fake.layerImage(of: app, layerID: 5, sublayers: false) == own)

        fake.setDrawsSublayers(false)
        let older = try await fake.layerImage(of: app, layerID: 5, sublayers: true)
        #expect(older.png == own.png && !older.includesSublayers)
        #expect(fake.calls.map(\.name) == ["layerImage.sublayers", "layerImage", "layerImage.sublayers"])
        #expect(fake.calls.map(\.id) == [5, 5, 5])
    }

    @Test("It fails like the real client for apps that are gone, silent or too new")
    func failures() async throws {
        let fake = FakeViewProbeService()
        let app = FakeViewProbeService.app(on: testDevice)
        await #expect(throws: ViewProbeError.appNotRunning("Fixture")) { try await fake.hierarchy(of: app) }
        await #expect(throws: ViewProbeError.notLaunchedWithProbe("dev.tether.fixture")) {
            try await fake.app("dev.tether.fixture", on: testDevice)
        }

        let silent = FakeViewProbeService.app(on: testDevice, processID: 2, state: .notResponding)
        fake.add(silent)
        await #expect(throws: ViewProbeError.appNotResponding("Fixture")) { try await fake.screenshot(of: silent) }

        var newer = FakeViewProbeService.app(on: testDevice, processID: 3)
        newer.probeProtocols = 2...2
        fake.add(newer)
        await #expect(throws: ViewProbeError.versionMismatch(probe: 2...2, supported: 1...1)) { try await fake.hierarchy(of: newer) }

        fake.fail(with: .disconnected)
        await #expect(throws: ViewProbeError.disconnected) { try await fake.apps(on: testDevice) }
        fake.fail(with: nil)
        #expect(try await fake.apps(on: testDevice).count == 2)
    }

    @Test("Its launch environment is the real merge, recorded")
    func launchEnvironment() throws {
        let fake = FakeViewProbeService()
        let library = URL(filePath: "/Users/someone/TetherViewProbe.dylib")
        let environment = try fake.launchEnvironment(for: testDevice, bundleIdentifier: "dev.tether.fixture", library: library)
        #expect(environment[ViewProbeEnvironment.insertLibraries] == library.path)
        #expect(environment[ViewProbeEnvironment.bundleIdentifier] == "dev.tether.fixture")
        #expect(environment[ViewProbeEnvironment.socketDirectory] == fake.socketFolder.directory(for: testDevice).path)
        #expect(fake.launches.map(\.bundleIdentifier) == ["dev.tether.fixture"])
    }

    @Test("Layer images for many nodes skip nodes without area and keep going past failures")
    func layerImages() async throws {
        let fake = FakeViewProbeService()
        let app = FakeViewProbeService.app(on: testDevice)
        fake.add(app)
        let image = ViewProbeImage(png: FakeViewProbeService.samplePNG, pixelWidth: 30, pixelHeight: 30, scale: 3)
        fake.setImage(image, layerID: 11)
        let nodes = (1...20).map { ViewProbeNode(id: UInt64($0), layerID: UInt64($0 + 10), className: "UIView", frame: CGRect(x: 0, y: 0, width: 10, height: 10)) }
            + [ViewProbeNode(id: 99, className: "UIView", frame: CGRect(x: 0, y: 0, width: 0, height: 10))]
        let images = await fake.layerImages(of: app, nodes: nodes, concurrency: 3)
        #expect(images.count == 20)
        #expect(images[11] == image)
        #expect(images[99] == nil)
        #expect(fake.calls.filter { $0.name == "layerImage" }.count == 20)
    }
}
