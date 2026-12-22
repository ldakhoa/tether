import CoreGraphics
import Foundation
import ImageIO
import Testing
import TetherLookin
import TetherLookinTesting

@testable import TetherViewInspector

let simulator = LookinDevice.simulator("00000000-0000-0000-0000-00000000A001")

/// Polls `condition` on the main actor until it holds or `timeout` passes. The limit counts
/// polls, so the time other tests keep the actor busy does not use it up.
@MainActor
func waitUntil(
    timeout: Duration = .seconds(5), sourceLocation: SourceLocation = #_sourceLocation, _ condition: () -> Bool
) async {
    let pause = Duration.milliseconds(5)
    for _ in 0..<Int(timeout / pause) {
        if condition() { return }
        try? await Task.sleep(for: pause)
    }
    if !condition() { Issue.record("Timed out waiting for a condition", sourceLocation: sourceLocation) }
}

/// A small app screen as LookinServer reports it:
///
///     UIWindow 1 (layer 2)                          0,0 390×844
///       UIView 10 (layer 11), ProfileViewController 0,0 390×844
///         UIScrollView 20 (layer 21)                0,100 390×600, scrolled 50 down
///           UILabel 30 (layer 31)                   16,60 200×21  → on screen 16,110
///           UIView 40 (layer 41), hidden            0,0 390×200
///             UILabel 50 (layer 51)                 10,10 100×20
///         UIButton 60 (layer 61)                    16,760 358×50, no image
///         CALayer (layer 70)                        0,0 390×1
enum Sample {
    static let app = LookinApp(
        device: simulator, port: 47164, processID: 30, bundleIdentifier: "dev.example.profile", name: "Profile",
        deviceDescription: "iPhone 17 Pro", screenSize: CGSize(width: 390, height: 844), screenScale: 3)

    static func windows() -> [LookinViewNode] {
        [
            LookinViewNode(
                viewOID: 1, layerOID: 2, className: "UIWindow", classChain: ["UIWindow", "UIView", "UIResponder"],
                frame: CGRect(x: 0, y: 0, width: 390, height: 844), isKeyWindow: true,
                children: [
                    LookinViewNode(
                        viewOID: 10, layerOID: 11, className: "UIView", classChain: ["UIView", "UIResponder"],
                        frame: CGRect(x: 0, y: 0, width: 390, height: 844),
                        viewController: LookinObjectReference(oid: 12, className: "ProfileViewController"),
                        children: [
                            LookinViewNode(
                                viewOID: 20, layerOID: 21, className: "UIScrollView",
                                classChain: ["UIScrollView", "UIView", "UIResponder"],
                                frame: CGRect(x: 0, y: 100, width: 390, height: 600),
                                bounds: CGRect(x: 0, y: 50, width: 390, height: 600),
                                children: [
                                    LookinViewNode(
                                        viewOID: 30, layerOID: 31, className: "UILabel",
                                        classChain: ["UILabel", "UIView", "UIResponder"],
                                        frame: CGRect(x: 16, y: 60, width: 200, height: 21)),
                                    LookinViewNode(
                                        viewOID: 40, layerOID: 41, className: "UIView", classChain: ["UIView", "UIResponder"],
                                        frame: CGRect(x: 0, y: 0, width: 390, height: 200), isHidden: true,
                                        ivarNames: ["ProfileViewController._emptyView"],
                                        children: [
                                            LookinViewNode(
                                                viewOID: 50, layerOID: 51, className: "UILabel",
                                                classChain: ["UILabel", "UIView", "UIResponder"],
                                                frame: CGRect(x: 10, y: 10, width: 100, height: 20))
                                        ]),
                                ]),
                            LookinViewNode(
                                viewOID: 60, layerOID: 61, className: "UIButton",
                                classChain: ["UIButton", "UIControl", "UIView", "UIResponder"],
                                frame: CGRect(x: 16, y: 760, width: 358, height: 50), canCaptureImage: false),
                            LookinViewNode(
                                viewOID: nil, layerOID: 70, className: "CALayer", classChain: ["CALayer", "NSObject"],
                                frame: CGRect(x: 0, y: 0, width: 390, height: 1)),
                        ]),
                ])
        ]
    }

    /// A service with the sample app, label texts, a real image for the label, and attributes for it.
    static func service(app: LookinApp = app) -> FakeLookinService {
        let service = FakeLookinService()
        service.add(app, windows: windows())
        service.setProperty(.text, of: 30, to: "Jane Appleseed")
        service.setProperty(.text, of: 50, to: "Nothing here")
        service.setProperty(.currentTitle, of: 60, to: "Edit Profile")
        service.setImage(LookinImage(png: twoByTwoPNG, pixelWidth: 2, pixelHeight: 2), layerOID: 31)
        service.setAttributes(
            [
                LookinAttributeGroup(
                    identifier: "l",
                    sections: [
                        LookinAttributeSection(
                            identifier: "l_f",
                            attributes: [
                                LookinAttribute(identifier: "l_f_f", type: .rect, value: .rect(CGRect(x: 16, y: 60, width: 200, height: 21)))
                            ])
                    ]),
                LookinAttributeGroup(
                    identifier: "vl",
                    sections: [
                        LookinAttributeSection(
                            identifier: "vl_v",
                            attributes: [
                                LookinAttribute(identifier: "vl_v_h", type: .bool, value: .bool(false)),
                                LookinAttribute(identifier: "vl_v_o", type: .float, value: .number(0.5)),
                            ]),
                        LookinAttributeSection(
                            identifier: "vl_b",
                            attributes: [
                                LookinAttribute(identifier: "vl_b_b", type: .color, value: .color(LookinColor(red: 0, green: 0.5, blue: 1)))
                            ]),
                    ]),
                LookinAttributeGroup(
                    identifier: "lb",
                    sections: [
                        LookinAttributeSection(
                            identifier: "lb_t",
                            attributes: [
                                LookinAttribute(identifier: "lb_t_t", type: .string, value: .string("Jane Appleseed")),
                                LookinAttribute(identifier: "lb_x_y", type: .double, value: .number(1.23456)),
                            ])
                    ]),
                LookinAttributeGroup(
                    identifier: "custom", title: "Profile",
                    sections: [
                        LookinAttributeSection(
                            identifier: "custom_a",
                            attributes: [
                                LookinAttribute(identifier: "custom_a_a", title: "Followers", type: .int, value: .integer(42))
                            ])
                    ]),
            ], layerOID: 31)
        return service
    }

    /// A 2×2 opaque PNG.
    static let twoByTwoPNG: Data = {
        let context = CGContext(
            data: nil, width: 2, height: 2, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.setFillColor(CGColor(srgbRed: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 2, height: 2))
        let data = NSMutableData()
        let destination = CGImageDestinationCreateWithData(data, "public.png" as CFString, 1, nil)!
        CGImageDestinationAddImage(destination, context.makeImage()!, nil)
        CGImageDestinationFinalize(destination)
        return data as Data
    }()
}
