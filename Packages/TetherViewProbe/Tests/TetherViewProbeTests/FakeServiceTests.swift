import CoreGraphics
import Foundation
import Testing

import TetherViewProbe
import TetherViewProbeTesting

@Suite("Fake view probe service")
struct FakeServiceTests {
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
