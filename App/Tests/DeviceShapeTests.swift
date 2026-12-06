import CoreGraphics
import Testing
import TetherCore
@testable import Tether

struct DeviceShapeTests {
    private func device(
        _ modelName: String, _ identifier: String?, platform: DevicePlatform = .iOS
    ) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(modelName), name: modelName, kind: .simulator, platform: platform, osVersion: "27.0",
            modelName: modelName, modelIdentifier: identifier, state: .booted, backendID: "test"
        )
    }

    @Test(arguments: [
        ("iPhone 17", "iPhone18,3", CGSize(width: 402, height: 874), DeviceShape.Family.phoneWithIsland),
        ("iPhone 16 Pro Max", "iPhone17,2", CGSize(width: 440, height: 956), .phoneWithIsland),
        ("iPhone 16e", "iPhone17,5", CGSize(width: 390, height: 844), .phoneWithNotch),
        ("iPhone 14", "iPhone14,7", CGSize(width: 390, height: 844), .phoneWithNotch),
        ("iPhone 11", "iPhone12,1", CGSize(width: 414, height: 896), .phoneWithNotch),
        ("iPhone SE (3rd generation)", "iPhone14,6", CGSize(width: 375, height: 667), .phoneWithHomeButton),
        ("iPhone 8", "iPhone10,4", CGSize(width: 375, height: 667), .phoneWithHomeButton),
    ])
    func phonesGetTheirFamily(name: String, identifier: String, size: CGSize, family: DeviceShape.Family) {
        #expect(DeviceShapeCatalog.family(for: device(name, identifier), screenSize: size) == family)
    }

    @Test func aFoldableThatIsNotRunningIsDrawnWithItsCoverDisplay() {
        let duo = device("iPhone Duo", "iPhone19,4")
        #expect(duo.placeholderScreenSize == DeviceShapeCatalog.coverDisplaySize)
        #expect(DeviceShapeCatalog.family(for: duo, screenSize: duo.placeholderScreenSize) == .foldableCover)
        #expect(device("iPhone 17", "iPhone18,3").placeholderScreenSize == CGSize(width: 402, height: 874))
    }

    @Test func phonesWithoutAnIdentifierAreRecognisedByNameAndSize() {
        let size = CGSize(width: 393, height: 852)
        #expect(DeviceShapeCatalog.family(for: device("iPhone 18 Pro", nil), screenSize: size) == .phoneWithIsland)
        #expect(DeviceShapeCatalog.family(for: device("iPhone 13 mini", nil), screenSize: size) == .phoneWithNotch)
        // A 16:9 screen is a Home-button phone whatever it is called.
        #expect(DeviceShapeCatalog.family(for: device("Some Phone", nil), screenSize: CGSize(width: 375, height: 667))
            == .phoneWithHomeButton)
    }

    @Test(arguments: [
        ("iPad (A16)", "iPad15,7", CGSize(width: 820, height: 1180), DeviceShape.Family.tablet),
        ("iPad Pro 13-inch (M4)", "iPad16,5", CGSize(width: 1032, height: 1376), .tablet),
        ("iPad (9th generation)", "iPad12,1", CGSize(width: 810, height: 1080), .tabletWithHomeButton),
        ("iPad (6th generation)", "iPad7,5", CGSize(width: 768, height: 1024), .tabletWithHomeButton),
    ])
    func tabletsGetTheirFamily(name: String, identifier: String, size: CGSize, family: DeviceShape.Family) {
        let iPad = device(name, identifier, platform: .iPadOS)
        #expect(DeviceShapeCatalog.family(for: iPad, screenSize: size) == family)
    }

    @Test func watchesGetAWatchAndOnlyAnUltraHasTheActionButton() {
        let watch = device("Apple Watch Series 11 (46mm)", "Watch7,1", platform: .watchOS)
        #expect(DeviceShapeCatalog.family(for: watch, screenSize: CGSize(width: 208, height: 248)) == .watch)
        let ultra = device("Apple Watch Ultra 2 (49mm)", "Watch7,5", platform: .watchOS)
        #expect(DeviceShapeCatalog.family(for: ultra, screenSize: CGSize(width: 205, height: 251)) == .watchWithActionButton)
    }

    @Test func androidDevicesGetTheirOwnShapes() {
        let phone = device("Pixel 9", "tokay", platform: .android)
        #expect(DeviceShapeCatalog.family(for: phone, screenSize: CGSize(width: 412, height: 915)) == .androidPhone)

        let tablet = device("Pixel Tablet", "tangorpro", platform: .android)
        #expect(DeviceShapeCatalog.family(for: tablet, screenSize: CGSize(width: 800, height: 1280)) == .androidTablet)

        let book = device("Pixel 9 Pro Fold", "pixel_9_pro_fold", platform: .android)
        #expect(DeviceShapeCatalog.family(for: book, screenSize: CGSize(width: 411, height: 923)) == .androidFoldableCover)
        #expect(DeviceShapeCatalog.family(for: book, screenSize: CGSize(width: 791, height: 820)) == .androidFoldableInner)

        let flip = device("Galaxy Z Flip6", "b6q", platform: .android)
        #expect(DeviceShapeCatalog.family(for: flip, screenSize: CGSize(width: 400, height: 420)) == .androidFlipCover)
        #expect(DeviceShapeCatalog.family(for: flip, screenSize: CGSize(width: 411, height: 1006)) == .androidFlipInner)
    }

    @Test func otherPlatformsFallBackToTheGenericShape() {
        let tv = device("Apple TV 4K", nil, platform: .tvOS)
        #expect(DeviceShapeCatalog.family(for: tv, screenSize: CGSize(width: 960, height: 540)) == .generic)
    }

    @Test(arguments: [
        DeviceShape.Family.phoneWithIsland, .phoneWithNotch, .phoneWithHomeButton, .tablet, .tabletWithHomeButton, .generic,
        .watch, .watchWithActionButton, .androidPhone, .androidTablet, .androidFoldableCover, .androidFoldableInner,
        .androidFlipCover, .androidFlipInner,
    ])
    func everyFramedShapeIsConsistent(family: DeviceShape.Family) {
        let size = CGSize(width: 400, height: 860)
        let shape = DeviceShape.make(family, screenSize: size)
        #expect(shape.hasFrame)
        #expect(shape.bodyCornerRadius >= shape.screenCornerRadius)
        #expect(shape.insets.top > 0 && shape.insets.left > 0 && shape.insets.bottom > 0 && shape.insets.right > 0)
        #expect(shape.hasHomeButton == (family == .phoneWithHomeButton || family == .tabletWithHomeButton))
        let layout = MirrorGeometry.canvasLayout(displaySize: size, shape: shape)
        // Every side button lies along the body's edge.
        for button in shape.buttons {
            let extent = button.edge == .top ? layout.body.width : layout.body.height
            #expect(button.center - button.length / 2 > 0)
            #expect(button.center + button.length / 2 < extent)
        }
    }

    @Test func turningTheFrameOffKeepsOnlyTheScreen() {
        let shape = DeviceShape.make(.phoneWithIsland, screenSize: CGSize(width: 402, height: 874)).withoutFrame
        #expect(!shape.hasFrame)
        #expect(shape.buttons.isEmpty)
        #expect(shape.margin == 0)
        #expect(shape.insets == .zero)
    }

    @Test func shapesScaleWithTheScreen() {
        let small = DeviceShape.make(.phoneWithIsland, screenSize: CGSize(width: 402, height: 874))
        let large = DeviceShape.make(.phoneWithIsland, screenSize: CGSize(width: 440, height: 956))
        #expect(large.screenCornerRadius > small.screenCornerRadius)
        #expect(large.insets.left > small.insets.left)
    }
}
