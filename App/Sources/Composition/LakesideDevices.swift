import CoreGraphics
import Foundation
import ImageIO
import TetherCore
import TetherCoreTesting

/// Lakeside, the made-up cabin-booking app in `Tools/LakesideDemo`, as the `--demo` app shows it:
/// the devices someone testing it would have, each running Lakeside, and what Tether's inspector
/// finds there. Everything shown comes from Lakeside itself: the pictures are screenshots of it
/// (`App/DemoScreens`), and its names, log lines, requests, links and crash are the ones its
/// README lists. The unit-test host keeps `FakeBackend`'s own devices and content.
enum Lakeside {
    static let name = "Lakeside"
    /// The iOS app's bundle ID; its process and product are `LakesideDemo`.
    static let bundleID = "com.example.LakesideDemo"
    static let processName = "LakesideDemo"
    static let version = "1.0"
    /// The Android app's package and the watch app's bundle ID.
    static let androidPackage = "com.example.lakeside"
    static let watchBundleID = "com.example.LakesideDemo.watchkitapp"

    // MARK: Devices

    static let iPhoneID: DeviceID = "00000000-0000-0000-0000-00000000A001"
    static let iPadID: DeviceID = "00000000-0000-0000-0000-00000000A002"
    static let duoID: DeviceID = "00000000-0000-0000-0000-00000000A003"
    static let watchID: DeviceID = "00000000-0000-0000-0000-00000000A004"
    static let phoneID: DeviceID = "00000000-0000-0000-0000-00000000A005"
    /// An emulator's id is its AVD ID, as a real one's is.
    static let emulatorID: DeviceID = "Pixel_9"

    /// A booted iPhone, a shut-down iPad and a locked iPhone that is not connected: the devices of
    /// someone testing Lakeside.
    static func devices(backendID: String = "fake") -> [DeviceDescriptor] {
        [
            DeviceDescriptor(
                id: iPhoneID, name: "iPhone 17", kind: .simulator, platform: .iOS, osVersion: "26.3",
                modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: backendID
            ),
            DeviceDescriptor(
                id: iPadID, name: "iPad (A16)", kind: .simulator, platform: .iPadOS, osVersion: "26.3",
                modelName: "iPad (A16)", modelIdentifier: "iPad15,7", state: .shutdown, backendID: backendID
            ),
            DeviceDescriptor(
                id: phoneID, name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "26.3",
                modelName: "iPhone 17 Pro", modelIdentifier: "iPhone18,1", state: .unavailable, backendID: backendID,
                unavailabilityReason: "Locked", serialNumber: "C39XQ0000000"
            ),
        ]
    }

    /// The booted iPhone Duo `-DemoDuo` lists.
    static func duo(backendID: String = "fake") -> DeviceDescriptor {
        // The fake's Duo, under Lakeside's id and the name a simulator gets. Its model is the
        // fake's, which `DeviceShapeCatalog` knows as foldable; the Duo needs the iOS 27 runtime.
        let fake = FakeBackend.sampleFoldable(backendID: backendID)
        return DeviceDescriptor(
            id: duoID, name: "iPhone Duo", kind: fake.kind, platform: fake.platform, osVersion: fake.osVersion,
            modelName: fake.modelName, modelIdentifier: fake.modelIdentifier, state: fake.state, backendID: backendID)
    }

    /// The running watch `-DemoCanvas` lists.
    static func watch(backendID: String = "fake") -> DeviceDescriptor {
        DeviceDescriptor(
            id: watchID, name: "Apple Watch Series 11 (46mm)", kind: .simulator, platform: .watchOS, osVersion: "26.3",
            modelName: "Apple Watch Series 11 (46mm)", modelIdentifier: "Watch7,18", state: .booted, backendID: backendID
        )
    }

    /// The Android emulator `-DemoAndroid` and `-DemoCanvas` list, stopped.
    static func emulator(backendID: String = "fake") -> DeviceDescriptor {
        DeviceDescriptor(
            id: emulatorID, name: "Pixel 9", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Pixel 9", modelIdentifier: "pixel_9", state: .shutdown, backendID: backendID
        )
    }

    // MARK: Sessions

    /// A session for one of Lakeside's devices: its screen the size of the device's, showing
    /// Lakeside in `appearance`, with Lakeside's apps, reports and log lines.
    static func session(for device: DeviceDescriptor, appearance: Appearance, screens: LakesideScreens = .main) -> FakeSession {
        let session: FakeSession
        switch device.platform {
        case .iPadOS:
            session = FakeSession(device: device, pixelSize: screens.pixelSize(of: .iPad), scale: screens.scale(of: .iPad))
            session.showPictures(screens.pictures(of: .iPad))
        case .watchOS:
            session = FakeSession(device: device, pixelSize: screens.pixelSize(of: .watch), scale: screens.scale(of: .watch))
            session.showPictures(screens.pictures(of: .watch))
        case .android:
            session = FakeSession(device: device, pixelSize: screens.pixelSize(of: .pixel), scale: screens.scale(of: .pixel))
            session.showPictures(screens.pictures(of: .pixel))
        default:
            if DeviceShapeCatalog.isFoldable(device) {
                session = FakeSession.iPhoneDuo(device: device)
                session.showPictures(screens.pictures(of: .duoCover), inner: screens.pictures(of: .duoInner))
            } else {
                session = FakeSession(device: device, pixelSize: screens.pixelSize(of: .iPhone), scale: screens.scale(of: .iPhone))
                session.showPictures(screens.pictures(of: .iPhone))
            }
        }
        session.setAppearance(appearance)
        let screen = LakesideScreens.Screen(device: device)
        session.setUITree(screens.uiTree(of: screen))
        if device.platform == .android {
            session.setApps(LakesideContent.androidApps)
        } else if device.platform == .watchOS {
            session.setApps(LakesideContent.watchApps)
        } else {
            session.setApps(LakesideContent.apps)
        }
        session.setReports(LakesideContent.reports())
        session.setReportContents(LakesideContent.reportContents(osVersion: device.osVersion))
        session.setLogs(LakesideContent.logs(platform: device.platform))
        return session
    }
}

/// The pictures of Lakeside the demo's mirrors show, and the accessibility elements on them: the
/// listing screen, a screenshot of Lakeside on each kind of device, in light and dark. They are
/// bundled from `App/DemoScreens` (see the README there).
struct LakesideScreens: Sendable {
    /// One device's screen.
    enum Screen: String, CaseIterable, Sendable {
        case iPhone = "iphone"
        case iPad = "ipad"
        case duoCover = "duo-cover"
        case duoInner = "duo-inner"
        case pixel
        case watch

        init(device: DeviceDescriptor) {
            switch device.platform {
            case .iPadOS: self = .iPad
            case .watchOS: self = .watch
            case .android: self = .pixel
            default: self = DeviceShapeCatalog.isFoldable(device) ? .duoCover : .iPhone
            }
        }
    }

    /// What `App/DemoScreens/lakeside-<screen>.json` says: the upright screen's size in points,
    /// the device's pixels per point, and the accessibility elements on the picture.
    struct Layout: Decodable, Sendable {
        var size: [Double]
        var scale: Double
        var elements: [Element]

        var pointSize: CGSize { CGSize(width: size[0], height: size[1]) }
    }

    /// An accessibility element on the screen, in points of the upright screen.
    struct Element: Decodable, Sendable, Hashable {
        var role: String
        var label: String?
        var value: String?
        var identifier: String?
        var frame: [Double]
        var traits: [String]?

        var rect: CGRect { CGRect(x: frame[0], y: frame[1], width: frame[2], height: frame[3]) }
        var isHeading: Bool { traits?.contains("header") == true }
    }

    static let main = LakesideScreens(bundle: .main)

    private let bundle: Bundle

    init(bundle: Bundle) { self.bundle = bundle }

    /// The screen's layout; the size of the device's real screen, with no elements, when the
    /// layout is not bundled.
    func layout(of screen: Screen) -> Layout {
        if let url = bundle.url(forResource: "lakeside-\(screen.rawValue)", withExtension: "json"),
           let data = try? Data(contentsOf: url),
           let layout = try? JSONDecoder().decode(Layout.self, from: data) {
            return layout
        }
        return Self.fallbackLayouts[screen]!
    }

    /// The native panel's size in pixels: the upright screen's, turned back for the Duo's inner
    /// screen, which is a portrait panel held on its side.
    func pixelSize(of screen: Screen) -> CGSize {
        let layout = layout(of: screen)
        let size = CGSize(
            width: (layout.pointSize.width * layout.scale).rounded(), height: (layout.pointSize.height * layout.scale).rounded())
        return screen == .duoInner ? CGSize(width: size.height, height: size.width) : size
    }

    func scale(of screen: Screen) -> Double { layout(of: screen).scale }

    /// The screen's pictures, in every appearance and shape bundled: `lakeside-<screen>-<appearance>`
    /// and `lakeside-<screen>-landscape-<appearance>`. Nil when none is bundled, which leaves the
    /// mirror showing its test pattern.
    func pictures(of screen: Screen) -> FakeScreenPictures? {
        var pictures: [Appearance: [CGImage]] = [:]
        for appearance in Appearance.allCases {
            for variant in [screen.rawValue, "\(screen.rawValue)-landscape"] {
                if let image = picture(named: "lakeside-\(variant)-\(appearance.rawValue)") {
                    pictures[appearance, default: []].append(image)
                }
            }
        }
        let sorted = FakeScreenPictures(pictures)
        return sorted.isEmpty ? nil : sorted
    }

    /// One picture, decoded now so the first frame does not wait for it.
    func picture(named name: String) -> CGImage? {
        guard let url = bundle.url(forResource: name, withExtension: "heic"),
              let source = CGImageSourceCreateWithURL(url as CFURL, nil)
        else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
    }

    /// The elements as `describe_ui` and the inspector's tools read them: Lakeside's window with
    /// the elements in reading order.
    func uiTree(of screen: Screen) -> UIElement {
        let layout = layout(of: screen)
        return UIElement(
            role: "Application", label: Lakeside.name, frame: CGRect(origin: .zero, size: layout.pointSize),
            children: layout.elements.map { element in
                UIElement(
                    role: element.role, label: element.label, value: element.value, identifier: element.identifier,
                    frame: element.rect, traits: element.traits ?? [])
            })
    }

    /// The screens' sizes when their layouts are not bundled: the devices' real screens.
    private static let fallbackLayouts: [Screen: Layout] = [
        .iPhone: Layout(size: [402, 874], scale: 3, elements: []),
        .iPad: Layout(size: [820, 1180], scale: 2, elements: []),
        .duoCover: Layout(size: [466, 678], scale: 3, elements: []),
        .duoInner: Layout(size: [951, 669], scale: 3, elements: []),
        .pixel: Layout(size: [411.43, 923.43], scale: 2.625, elements: []),
        .watch: Layout(size: [208, 248], scale: 2, elements: []),
    ]
}
