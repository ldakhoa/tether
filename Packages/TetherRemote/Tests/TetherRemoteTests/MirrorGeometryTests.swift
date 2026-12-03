import CoreGraphics
import Testing
@testable import TetherRemoteClient

/// The mapping from a finger on the client's view to the point sent to the Mac.
struct MirrorGeometryTests {
    /// A 402×874 pt phone shown in a view twice as wide as it needs, so the picture is centred
    /// with bars on both sides.
    let info = StreamInfo(
        streamId: 1, deviceId: "phone", codec: .h264, width: 1206, height: 2622,
        pointWidth: 402, pointHeight: 874, orientation: .portrait,
        capabilities: RemoteCapabilities(touch: true, multiTouch: true, keyboard: true, buttons: true, rotation: true)
    )
    let view = CGSize(width: 804, height: 874)

    @Test func pointOnThePictureIsNormalized() throws {
        // The picture spans x 201...603; its middle and a point near the top right.
        let middle = try #require(MirrorGeometry.normalizedPoint(CGPoint(x: 402, y: 437), in: view, info: info, orientation: .portrait))
        #expect(abs(middle.x - 0.5) < 0.001 && abs(middle.y - 0.5) < 0.001)

        let corner = try #require(MirrorGeometry.normalizedPoint(CGPoint(x: 201 + 0.846 * 402, y: 0.484 * 874), in: view, info: info, orientation: .portrait))
        #expect(abs(corner.x - 0.846) < 0.001 && abs(corner.y - 0.484) < 0.001)
    }

    @Test func pointBesideThePictureIsIgnoredUnlessClamped() throws {
        #expect(MirrorGeometry.normalizedPoint(CGPoint(x: 100, y: 437), in: view, info: info, orientation: .portrait) == nil)
        let clamped = try #require(
            MirrorGeometry.normalizedPoint(CGPoint(x: 100, y: 437), in: view, info: info, orientation: .portrait, clamped: true)
        )
        #expect(clamped.x == 0 && abs(clamped.y - 0.5) < 0.001)
    }

    @Test func landscapeMapsBackToThePortraitScreen() throws {
        // Turned left (home indicator on the right): the picture is 874×402 upright. Its top-left
        // corner is the portrait screen's top-right.
        let wide = CGSize(width: 874, height: 402)
        let corner = try #require(MirrorGeometry.normalizedPoint(CGPoint(x: 0, y: 0), in: wide, info: info, orientation: .landscapeLeft))
        let opposite = try #require(MirrorGeometry.normalizedPoint(CGPoint(x: 874, y: 402), in: wide, info: info, orientation: .landscapeLeft))
        #expect(Set([corner.x, corner.y, opposite.x, opposite.y].map { ($0 * 1000).rounded() / 1000 }).isSubset(of: [0, 1]))
        #expect(corner != opposite)
    }
}
