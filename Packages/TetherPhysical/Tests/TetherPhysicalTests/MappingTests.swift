import CoreGraphics
import CoreVideo
import Foundation
import IOSurface
import Synchronization
import TetherCore
import Testing

@testable import TetherPhysical

@Suite("Devices")
struct DeviceMappingTests {
    private func devices() throws -> [DCDevice] {
        try Fixture.result("list-devices", as: DeviceListResult.self).devices
    }

    private func device(_ id: String) throws -> DCDevice {
        try #require(devices().first { $0.identifier == id })
    }

    @Test func phoneOnWiFiIsUsable() throws {
        let record = try #require(PhysicalMapping.record(for: device(Fixture.phoneID)))
        let descriptor = record.descriptor
        #expect(descriptor.id == DeviceID(Fixture.phoneID))
        #expect(descriptor.name == "Test iPhone")
        #expect(descriptor.kind == .physical)
        #expect(descriptor.platform == .iOS)
        #expect(descriptor.osVersion == "27.2.1")
        #expect(descriptor.modelName == "iPhone 18 Pro Max")
        #expect(descriptor.modelIdentifier == "iPhone19,7")
        #expect(descriptor.state == .booted)
        #expect(descriptor.unavailabilityReason == nil)
        #expect(descriptor.connection == .wifi)
        #expect(descriptor.backendID == "physical")
        #expect(record.udid == "00000000-000000000000A001")
        #expect(record.isSimulator == false)
        #expect(record.transportType == "localNetwork")
        #expect(descriptor.serialNumber == "SERIAL0000")
    }

    @Test func serialNumberIsKeptForRealDevicesOnly() throws {
        let iPad = try #require(PhysicalMapping.record(for: device(Fixture.iPadID)))
        #expect(iPad.descriptor.serialNumber == "SERIAL0000")
        let simulator = try #require(PhysicalMapping.record(for: device(Fixture.simulatorID), includeSimulators: true))
        #expect(simulator.descriptor.serialNumber == nil)
    }

    @Test func theHousingsFinishIsReadInBothItsForms() throws {
        func color(_ json: String, of id: String = Fixture.phoneID) throws -> String? {
            var device = try device(id)
            var hardware = try #require(device.hardware)
            hardware.enclosureColor = try JSONDecoder().decode(JSONValue.self, from: Data(json.utf8))
            device.hardwareProperties = hardware
            device.properties?.hardware = hardware
            return try #require(PhysicalMapping.record(for: device, includeSimulators: true)).descriptor.enclosureColor
        }
        #expect(try color(#"{"index": 8}"#) == "8")
        #expect(try color(#"{"rgb": [51, 102, 9]}"#) == "#336609")
        // Whatever else a later version may say draws the model's own finish.
        for json in ["{}", "8", "null", #""8""#, #"{"index": 8.5}"#, #"{"rgb": [1, 2]}"#, #"{"rgb": [1, 2, 256]}"#, #"{"rgb": [1, 2, "3"]}"#] {
            #expect(try color(json) == nil, "\(json)")
        }
        #expect(try color(#"{"index": 8}"#, of: Fixture.simulatorID) == nil)
        #expect(try PhysicalMapping.record(for: device(Fixture.phoneID))?.descriptor.enclosureColor == nil)
    }

    @Test func unreachableWatchSaysWhatToDo() throws {
        let record = try #require(PhysicalMapping.record(for: device(Fixture.watchID)))
        #expect(record.descriptor.platform == .watchOS)
        #expect(record.descriptor.state == .unavailable)
        #expect(record.descriptor.unavailabilityReason?.contains("paired iPhone") == true)
        #expect(record.descriptor.connection == nil)
    }

    @Test func disconnectedIPad() throws {
        let record = try #require(PhysicalMapping.record(for: device(Fixture.iPadID)))
        #expect(record.descriptor.platform == .iPadOS)
        #expect(record.descriptor.state == .unavailable)
        #expect(record.descriptor.unavailabilityReason?.hasPrefix("Not connected") == true)
    }

    @Test func aCabledDeviceThatCannotBeReachedIsNotToldToConnectACable() throws {
        var phone = try device(Fixture.phoneID)
        phone.properties?.connection?.state = "unavailable"
        #expect(PhysicalMapping.record(for: phone)?.descriptor.canBePaired == false)
        let cabled = try #require(PhysicalMapping.record(for: phone, isCabled: true)).descriptor
        #expect(cabled.unavailabilityReason == DeviceDescriptor.cabledButNotReadyReason)
        #expect(cabled.canBePaired)
        // devicectl can leave the pairing out for a device this Mac does not know yet.
        phone.properties?.connection?.pairingState = nil
        phone.connectionProperties?.pairingState = nil
        #expect(PhysicalMapping.record(for: phone, isCabled: true)?.descriptor.isNotPaired == true)
        // The UDID as devicectl writes it and as USB reports it.
        #expect(USBDeviceMonitor.serialNumber(forUDID: "00000000-00000000A001") == USBDeviceMonitor.serialNumber(forUDID: "0000000000000000a001"))
    }

    @Test func simulatorsOnlyWhenAsked() throws {
        let simulator = try device(Fixture.simulatorID)
        #expect(PhysicalMapping.record(for: simulator) == nil)
        let record = try #require(PhysicalMapping.record(for: simulator, includeSimulators: true))
        #expect(record.isSimulator)
        #expect(record.descriptor.kind == .simulator)
        #expect(record.descriptor.connection == nil)
        #expect(record.descriptor.state == .booted)
        #expect(record.udid == Fixture.simulatorID)
    }

    @Test func lockedSinceRestartIsUnavailable() throws {
        let lock = LockStateResult(passcodeRequired: true, unlockedSinceBoot: false)
        let record = try #require(PhysicalMapping.record(for: device(Fixture.phoneID), lockState: lock))
        #expect(record.descriptor.state == .unavailable)
        #expect(record.descriptor.unavailabilityReason?.contains("unlock it once") == true)
        // Locked now but unlocked once since restart is fine: CoreDevice can still reach it.
        let unlockedOnce = LockStateResult(passcodeRequired: true, unlockedSinceBoot: true)
        #expect(PhysicalMapping.record(for: try device(Fixture.phoneID), lockState: unlockedOnce)?.descriptor.state == .booted)
    }

    @Test func developerModeOff() throws {
        var phone = try device(Fixture.phoneID)
        phone.properties?.state?.developerModeStatus = .object(["disabled": .object([:])])
        let record = try #require(PhysicalMapping.record(for: phone))
        #expect(record.descriptor.state == .unavailable)
        #expect(record.descriptor.unavailabilityReason?.contains("Developer Mode") == true)
    }

    @Test func notPaired() throws {
        var phone = try device(Fixture.phoneID)
        phone.properties?.connection?.pairingState = "unpaired"
        #expect(PhysicalMapping.record(for: phone)?.descriptor.unavailabilityReason?.contains("Trust") == true)
    }

    @Test func legacyFieldsAreAFallback() throws {
        var phone = try device(Fixture.phoneID)
        phone.properties = nil
        let record = try #require(PhysicalMapping.record(for: phone))
        #expect(record.descriptor.name == "Test iPhone")
        #expect(record.descriptor.osVersion == "27.2.1")
        #expect(record.descriptor.connection == .wifi)
        #expect(record.descriptor.state == .booted)
    }

    @Test(arguments: [
        ("iPhone", "iOS", DevicePlatform.iOS),
        ("iPad", "iOS", .iPadOS),
        ("appleWatch", "watchOS", .watchOS),
        ("appleTV", "tvOS", .tvOS),
        ("realityDevice", "xrOS", .visionOS),
    ])
    func platforms(deviceType: String, platform: String, expected: DevicePlatform) {
        #expect(PhysicalMapping.platform(deviceType: deviceType, platform: platform) == expected)
    }

    @Test func macsAreLeftOut() {
        #expect(PhysicalMapping.platform(deviceType: "mac", platform: "macOS") == nil)
    }

    @Test func connections() {
        #expect(PhysicalMapping.connectionKind("wired") == .usb)
        #expect(PhysicalMapping.connectionKind("localNetwork") == .wifi)
        #expect(PhysicalMapping.connectionKind("sameMachine") == nil)
        #expect(PhysicalMapping.connectionKind(nil) == nil)
    }

    @Test func simulatorCapabilities() throws {
        let capabilities = PhysicalMapping.capabilities(features: try device(Fixture.simulatorID).featureIdentifiers)
        #expect(capabilities.contains(.display))
        #expect(capabilities.contains(.apps))
        #expect(capabilities.contains(.openURL))
        #expect(capabilities.contains(.rotation))
        #expect(capabilities.contains(.settings))
        #expect(capabilities.contains(.location))
        // The simulator reports no file transfer, so no app data or crash reports.
        #expect(!capabilities.contains(.appData))
        #expect(!capabilities.contains(.diagnosticReports))
        // Input comes from the driver, never from devicectl features.
        #expect(!capabilities.contains(.touch))
    }

    @Test func phoneCapabilitiesBeforeTunnel() throws {
        // A phone on Wi-Fi lists only connection features until CoreDevice opens a tunnel.
        #expect(PhysicalMapping.capabilities(features: try device(Fixture.phoneID).featureIdentifiers).isEmpty)
    }

    @Test func aDeviceListedBeforeItConnectsIsToldApartSoASessionAsksAgain() throws {
        // The session reads the list again for such a device once its first command connected it.
        #expect(PhysicalMapping.wasListedBeforeConnecting(features: try device(Fixture.phoneID).featureIdentifiers))
        #expect(!PhysicalMapping.wasListedBeforeConnecting(features: try device(Fixture.simulatorID).featureIdentifiers))
        // A connected device offers to disconnect, never to connect.
        let connected: Set<String> = [
            "com.apple.coredevice.feature.disconnectdevice", "com.apple.coredevice.feature.capturescreenshot",
        ]
        #expect(!PhysicalMapping.wasListedBeforeConnecting(features: connected))
        #expect(PhysicalMapping.capabilities(features: connected).contains(.display))
    }

    @Test func fileFeaturesGiveAppDataAndReports() {
        let features: Set<String> = ["com.apple.coredevice.feature.transferFiles", "com.apple.coredevice.feature.listFiles"]
        let capabilities = PhysicalMapping.capabilities(features: features)
        #expect(capabilities.contains(.appData))
        #expect(capabilities.contains(.diagnosticReports))
    }
}

@Suite("Display and orientation")
struct DisplayMappingTests {
    @Test func displayInfo() throws {
        let info = try #require(PhysicalMapping.displayInfo(try Fixture.result("displays", as: DisplaysResult.self)))
        #expect(info.pixelSize == CGSize(width: 1320, height: 2868))
        #expect(info.scale == 3)
        #expect(info.colorSpaceName == CGColorSpace.displayP3 as String)
    }

    @Test func landscapeNativeSizeIsMadePortrait() {
        let result = DisplaysResult(displays: [.init(primary: true, nativeSize: [2868, 1320], pointScale: 3)])
        #expect(PhysicalMapping.displayInfo(result)?.pixelSize == CGSize(width: 1320, height: 2868))
    }

    @Test func noDisplay() {
        #expect(PhysicalMapping.displayInfo(DisplaysResult(displays: [])) == nil)
        #expect(PhysicalMapping.displayInfo(DisplaysResult(displays: [.init(nativeSize: [0, 0])])) == nil)
    }

    /// A foldable's primary display is the cover one, also while it is off.
    @Test func theDisplayToShowIsTheOneThatIsOn() {
        func display(_ id: Int, active: Bool, primary: Bool) -> DisplaysResult.Display {
            .init(type: .init(integrated: .init()), active: active, backlightState: active ? "activeOn" : "off", displayId: id,
                  uniqueId: "display-\(id)", primary: primary)
        }
        #expect(DisplaysResult(displays: [display(1, active: false, primary: true), display(2, active: true, primary: false)]).shown?.displayId == 2)
        #expect(DisplaysResult(displays: [display(1, active: true, primary: true), display(2, active: false, primary: false)]).shown?.displayId == 1)
        #expect(DisplaysResult(displays: [.init(displayId: 1, primary: true)]).shown?.displayId == 1)
    }

    @Test func orientationFromFixture() throws {
        let result = try Fixture.result("orientation", as: OrientationResult.self)
        #expect(PhysicalMapping.orientation(from: result) == .portrait)
    }

    @Test func faceUpKeepsTheUprightOrientation() {
        let result = OrientationResult(deviceOrientation: "faceUp", deviceOrientationNonFlat: "landscapeLeft")
        #expect(PhysicalMapping.orientation(from: result) == .landscapeLeft)
        #expect(PhysicalMapping.orientation("faceDown") == nil)
    }

    @Test(arguments: DeviceOrientation.allCases)
    func orientationNamesRoundTrip(orientation: DeviceOrientation) {
        #expect(PhysicalMapping.orientation(PhysicalMapping.devicectlName(orientation)) == orientation)
    }

    @Test func displayRotationNames() {
        #expect(PhysicalMapping.orientation("rot0") == .portrait)
        #expect(PhysicalMapping.orientation("rot90") == .landscapeLeft)
        #expect(PhysicalMapping.orientation("rot180") == .portraitUpsideDown)
        #expect(PhysicalMapping.orientation("rot270") == .landscapeRight)
    }

    @Test func panelVideoRejectsTheOtherScreenAndEmptyFrames() throws {
        let cover = DisplayInfo(pixelSize: CGSize(width: 1398, height: 2034), scale: 3)
        let inner = DisplayInfo(pixelSize: CGSize(width: 2007, height: 2853), scale: 3)
        let surface = try #require(IOSurface(properties: [.width: 285, .height: 201, .bytesPerElement: 4, .pixelFormat: kCVPixelFormatType_32BGRA]))
        surface.lock(options: [], seed: nil)
        memset(surface.baseAddress, 0, surface.bytesPerRow * surface.height)
        surface.unlock(options: [], seed: nil)
        #expect(PanelVideo.nativeSurface(surface, for: inner, orientation: .landscapeRight) == nil)
        #expect(PanelVideo.nativeSurface(surface, for: inner, orientation: .landscapeRight, allowBlack: true) != nil)
        surface.lock(options: [], seed: nil)
        surface.baseAddress.storeBytes(of: UInt32.max, as: UInt32.self)
        surface.unlock(options: [], seed: nil)
        #expect(PanelVideo.nativeSurface(surface, for: cover, orientation: .landscapeRight) == nil)
        let rotated = try #require(PanelVideo.nativeSurface(surface, for: inner, orientation: .landscapeRight))
        #expect(rotated.width == 201 && rotated.height == 285)
        rotated.lock(options: .readOnly, seed: nil)
        defer { rotated.unlock(options: .readOnly, seed: nil) }
        #expect(rotated.baseAddress.load(fromByteOffset: 284 * rotated.bytesPerRow, as: UInt32.self) == UInt32.max)
    }

    @Test func lateScreenshotCannotOverwriteVideo() async throws {
        let info = DisplayInfo(pixelSize: CGSize(width: 20, height: 40), scale: 1)
        let start = ContinuousClock.now
        let elapsed = Mutex(Duration.zero)
        let display = PollingDisplay(info: info, interval: .milliseconds(100), now: { start + elapsed.withLock { $0 } },
                                     orientedSource: { throw CancellationError() })
        let image = try #require(IOSurface(properties: [.width: 20, .height: 40, .bytesPerElement: 4]))
        let video = try #require(IOSurface(properties: [.width: 20, .height: 40, .bytesPerElement: 4]))
        display.publish(video, video: true)
        display.publish(image, video: false)
        #expect(display.latestFrame?.surface === video)
        #expect(display.latestFrame?.sequence == 1)
        display.setLiveStream(true)
        elapsed.withLock { $0 = .milliseconds(1100) }
        display.publish(image, video: false)
        #expect(display.latestFrame?.surface === video)
        #expect(display.latestFrame?.sequence == 1)
        display.setLiveStream(false)
        display.publish(image, video: false)
        #expect(display.latestFrame?.surface === image)
    }

    /// Of two pictures that the connection delivers together, a mirror that only got the newer one
    /// would show the older one for twice as long.
    @Test func everyPictureOfABurstReachesAMirrorInItsOwnColours() async throws {
        let displayP3 = CGColorSpace.displayP3 as String
        let info = DisplayInfo(pixelSize: CGSize(width: 16, height: 16), scale: 1, colorSpaceName: displayP3)
        let display = PollingDisplay(info: info) { throw CancellationError() }
        let pictures = try (0..<3).map { _ in try #require(IOSurface(properties: [.width: 16, .height: 16, .bytesPerElement: 4])) }
        var mirror = display.frames(keeping: 3).makeAsyncIterator()
        var preview = display.frames().makeAsyncIterator()
        for picture in pictures { display.publish(picture, video: true) }
        for picture in pictures {
            let frame = try #require(await mirror.next())
            #expect(frame.surface === picture)
            #expect(frame.surface.isShownAsDrawn(colorSpaceName: displayP3))
        }
        #expect(await preview.next()?.surface === pictures[2])
    }

    @Test func screenshotsAreTakenOnlyWhileSomeoneWatches() async throws {
        let taken = Mutex(0)
        let context = try #require(CGContext(data: nil, width: 4, height: 8, bitsPerComponent: 8, bytesPerRow: 0,
                                             space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        let image = try #require(context.makeImage())
        let display = PollingDisplay(info: DisplayInfo(pixelSize: CGSize(width: 4, height: 8), scale: 1), interval: .milliseconds(1)) {
            taken.withLock { $0 += 1 }
            return image
        }
        #expect(taken.withLock { $0 } == 0)
        let mirror = Task { for await _ in display.frames() {} }
        while taken.withLock({ $0 }) < 3 { try await Task.sleep(for: .milliseconds(1)) }
        mirror.cancel()
        await mirror.value
        // One may still be under way.
        try await Task.sleep(for: .milliseconds(50))
        let before = taken.withLock { $0 }
        try await Task.sleep(for: .milliseconds(50))
        #expect(taken.withLock { $0 } == before)
    }

    /// A viewer who leaves gives their stream up while Swift holds the lock of their task, and a picture
    /// that wakes them needs that lock as well: neither may wait for the other.
    @Test func viewersLeaveWhilePicturesArrive() async throws {
        let display = PollingDisplay(info: DisplayInfo(pixelSize: CGSize(width: 16, height: 16), scale: 1)) {
            try await Task.sleep(for: .seconds(3600))
            throw CancellationError()
        }
        let surface = try #require(IOSurface(properties: [.width: 16, .height: 16, .bytesPerElement: 4]))
        let picture = DisplayFrame(surface: surface, sequence: 1)
        let isOver = Mutex(false)
        let publisher = Thread { while !isOver.withLock({ $0 }) { display.publish(picture.surface, video: true) } }
        publisher.start()
        defer { isOver.withLock { $0 = true } }

        let viewers = 5000
        let left = Mutex(0)
        Task {
            for _ in 0..<viewers {
                let seen = Mutex(0)
                let viewer = Task { for await _ in display.frames() { seen.withLock { $0 += 1 } } }
                while seen.withLock({ $0 }) < 2 { await Task.yield() }
                viewer.cancel()
                await viewer.value
                left.withLock { $0 += 1 }
            }
        }
        // Not awaited: it would never end if the two did wait for each other.
        let start = ContinuousClock.now
        while left.withLock({ $0 }) < viewers, ContinuousClock.now - start < .seconds(30) { try await Task.sleep(for: .milliseconds(10)) }
        #expect(left.withLock { $0 } == viewers)
    }

    @Test func captureColorSpaces() {
        #expect(ScreenCaptureDisplay.colorSpaceName(primaries: kCVImageBufferColorPrimaries_P3_D65 as String) == CGColorSpace.displayP3 as String)
        #expect(ScreenCaptureDisplay.colorSpaceName(primaries: kCVImageBufferColorPrimaries_ITU_R_2020 as String) == CGColorSpace.itur_2020 as String)
        #expect(ScreenCaptureDisplay.colorSpaceName(primaries: kCVImageBufferColorPrimaries_ITU_R_709_2 as String) == CGColorSpace.sRGB as String)
    }

    @Test func captureSourceMatchesUDIDForms() {
        #expect(ScreenCaptureSources.matches(uniqueID: "00000000000000000000A001", udid: "00000000-000000000000A001"))
        #expect(ScreenCaptureSources.matches(uniqueID: "abcdef", udid: "ABC-DEF"))
        #expect(!ScreenCaptureSources.matches(uniqueID: "abcdef", udid: "abcdeg"))
    }

    @Test func captureSourceMatchesByUDIDThenCoreDeviceIDThenAUniqueName() throws {
        let sources = [(uniqueID: "other-id", name: "Test iPad"), (uniqueID: "unrelated-id", name: "Test iPhone")]
        let udid = "00000000-0000A001"
        let coreID = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE"
        // The UDID wins when a source has it.
        let withUDID = try ScreenCaptureSources.match(sources + [(uniqueID: "000000000000a001", name: "x")], udid: udid, coreDeviceID: coreID, name: "Test iPhone")
        #expect(withUDID.index == 2 && withUDID.key == .udid)
        // Newer devices name the source with a UUID: the CoreDevice identifier.
        let withID = try ScreenCaptureSources.match(sources + [(uniqueID: coreID.lowercased(), name: "y")], udid: udid, coreDeviceID: coreID, name: "Test iPhone")
        #expect(withID.index == 2 && withID.key == .coreDeviceID)
        // Otherwise the one source named like the device.
        let byName = try ScreenCaptureSources.match(sources, udid: udid, coreDeviceID: coreID, name: "Test iPhone")
        #expect(byName.index == 1 && byName.key == .name)
        // Never a guess between two sources with the same name, or without a name.
        #expect(throws: ScreenCaptureSources.NoMatch.severalSourcesNamed) {
            try ScreenCaptureSources.match(sources + [(uniqueID: "third-id", name: "Test iPhone")], udid: udid, name: "Test iPhone")
        }
        #expect(throws: ScreenCaptureSources.NoMatch.nameless) { try ScreenCaptureSources.match(sources, udid: udid, name: nil) }
        #expect(throws: ScreenCaptureSources.NoMatch.notListed) { try ScreenCaptureSources.match(sources, udid: udid, name: "Missing") }
    }

    /// Two phones called the same, and only the other one's screen is on the cable.
    @Test func aCaptureSourceIsNotTakenByANameThatAnotherDeviceHas() throws {
        typealias Known = ScreenCaptureSources.KnownDevice
        let udid = "00000000-0000A001"
        let sources = [(uniqueID: "unrelated-id", name: "Anna\u{2019}s iPhone")]
        func match(_ others: [Known]) throws -> ScreenCaptureSources.MatchKey {
            let found = try ScreenCaptureSources.match(sources, udid: udid, coreDeviceID: "core-1", name: "Anna's iPhone", known: others)
            return found.key
        }
        // As a person reads them: the kind of apostrophe, the case and the spaces do not tell them apart.
        for name in ["Anna's iPhone", "Anna\u{2019}s\u{a0}iPhone ", "anna's iphone"] {
            #expect(throws: ScreenCaptureSources.NoMatch.nameOfAnotherDevice) {
                try match([Known(udid: "00000000-0000A002", coreDeviceID: "core-2", name: name)])
            }
        }
        #expect(try match([Known(udid: "00000000-0000A002", coreDeviceID: "core-2", name: "Anna's iPad")]) == .name)
        // The same phone under an identifier from an earlier pairing.
        #expect(try match([Known(udid: "000000000000a001", coreDeviceID: "core-0", name: "Anna's iPhone")]) == .name)
        // Its own identifier needs no name.
        let own = try ScreenCaptureSources.match([(uniqueID: "000000000000A001", name: "Anna's iPhone")], udid: udid, name: "Anna's iPhone",
                                                 known: [Known(udid: "00000000-0000A002", coreDeviceID: "core-2", name: "Anna's iPhone")])
        #expect(own.key == .udid)
    }

    /// A phone that was replaced stays listed, and the new one got its name with the backup.
    @Test(arguments: [
        ("wired", nil, true), ("wired", "localNetwork", false), ("wired", "wired", false), ("wired", "sameMachine", false),
        ("localNetwork", nil, false), (nil, nil, false),
    ] as [(String?, String?, Bool)])
    func aNameCountsBesideADeviceThatIsNotConnected(wanted: String?, twin: String?, isTaken: Bool) throws {
        typealias Known = ScreenCaptureSources.KnownDevice
        let udid = "00000000-0000A001"
        let known = [
            Known(udid: udid, coreDeviceID: "core-1", name: "Test iPhone", transport: wanted),
            Known(udid: "00000000-0000A002", coreDeviceID: "core-2", name: "Test iPhone", transport: twin),
            Known(udid: "00000000-0000A003", coreDeviceID: "core-3", name: "Test iPhone"),
        ]
        let search = Result {
            try ScreenCaptureSources.match([(uniqueID: "unrelated-id", name: "Test iPhone")], udid: udid, coreDeviceID: "core-1",
                                           name: "Test iPhone", known: known)
        }
        if isTaken {
            #expect(try search.get().key == .name)
        } else {
            #expect(throws: ScreenCaptureSources.NoMatch.nameOfAnotherDevice) { try search.get() }
        }
    }

    /// The other phone was renamed since it was listed, but its source has its identifier.
    @Test(arguments: ["00000000-0000A002", "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE"])
    func aCaptureSourceWithAnotherDevicesIdentifierIsNeverTaken(identifier: String) {
        let other = ScreenCaptureSources.KnownDevice(udid: "00000000-0000A002", coreDeviceID: "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE", name: "Old name")
        #expect(throws: ScreenCaptureSources.NoMatch.sourceOfAnotherDevice) {
            try ScreenCaptureSources.match([(uniqueID: identifier.lowercased(), name: "Test iPhone")], udid: "00000000-0000A001",
                                           name: "Test iPhone", known: [other])
        }
    }
}

@Suite("Apps")
struct AppMappingTests {
    private func apps() throws -> [DCApp] { try Fixture.result("apps", as: AppsResult.self).apps }

    @Test func flags() throws {
        let apps = try apps()
        let byID = Dictionary(uniqueKeysWithValues: apps.map { ($0.bundleIdentifier, PhysicalMapping.appInfo($0)) })
        let settings = try #require(byID["com.apple.Preferences"])
        #expect(settings.name == "Settings")
        #expect(settings.isSystemApp)
        #expect(settings.isRemovable == false)
        #expect(settings.isDeveloperApp == false)

        // A removable Apple app is still a system app: it ships with the OS.
        let stocks = try #require(byID["com.apple.stocks"])
        #expect(stocks.isSystemApp)
        #expect(stocks.isRemovable == true)

        let store = try #require(byID["com.example.store-app"])
        #expect(!store.isSystemApp)
        #expect(store.isDeveloperApp == false)

        let developer = try #require(byID["com.example.dev-app"])
        #expect(!developer.isSystemApp)
        #expect(developer.isDeveloperApp == true)
        #expect(developer.version == "1.0")
    }

    @Test func runningAppsMatchExecutablesToBundles() throws {
        let processes = try Fixture.result("processes", as: ProcessesResult.self)
        let running = PhysicalMapping.runningApps(processes, apps: try apps())
        #expect(running["com.apple.Preferences"] == 401)
        // /var and /private/var are the same place.
        #expect(running["com.example.dev-app"] == 502)
        #expect(running["com.example.store-app"] == 603)
        #expect(running["com.apple.stocks"] == nil)
        #expect(running.count == 3)
    }

    @Test func extensionsAreNotTheirApp() {
        let app = DCApp(bundleIdentifier: "com.example.app", url: "file:///var/containers/Bundle/Application/X/App.app/")
        let processes = ProcessesResult(runningProcesses: [
            .init(processIdentifier: 7, executable: "file:///var/containers/Bundle/Application/X/App.app/PlugIns/Widget.appex/Widget")
        ])
        #expect(PhysicalMapping.runningApps(processes, apps: [app]).isEmpty)
    }

    @Test func foregroundCandidatesPreferRunningApps() throws {
        let running = PhysicalMapping.runningApps(try Fixture.result("processes", as: ProcessesResult.self), apps: try apps())
        let infos = try apps().map { PhysicalMapping.appInfo($0, runningPIDs: running) }
        #expect(Set(PhysicalDeviceSession.foregroundCandidates(infos)) == ["com.apple.Preferences", "com.example.dev-app", "com.example.store-app"])
        // Simulators report no executables: every app is a candidate.
        let notRunning = try apps().map { PhysicalMapping.appInfo($0) }
        #expect(PhysicalDeviceSession.foregroundCandidates(notRunning).count == notRunning.count)
        let springboard = AppInfo(bundleID: "com.apple.springboard", name: "SpringBoard", isSystemApp: true)
        #expect(!PhysicalDeviceSession.foregroundCandidates([springboard]).contains("com.apple.springboard"))
    }
}

@Suite("Settings")
struct SettingsMappingTests {
    @Test func phoneAppearance() throws {
        let state = PhysicalMapping.settings(from: try Fixture.result("appearance", as: AppearanceResult.self))
        #expect(state.appearance == .light)
        #expect(state.contentSize == .large)
        #expect(state.increaseContrast == false)
        #expect(state.reduceMotion == false)
        #expect(state.reduceTransparency == false)
        #expect(state.showBorders == false)
        #expect(state.colorFilter == ColorFilter.none)
        #expect(state.liquidGlass == 0.5)
        // devicectl cannot read these: they stay unknown.
        #expect(state.voiceOver == nil)
        #expect(state.volume == nil)
        #expect(state.slowAnimations == nil)
        #expect(state.audioOutput == nil)
        #expect(state.audioInput == nil)
        #expect(state.simulatedLocation == nil)
    }

    @Test func simulatorHasNoLiquidGlassValue() throws {
        let state = PhysicalMapping.settings(from: try Fixture.result("appearance-simulator", as: AppearanceResult.self))
        #expect(state.liquidGlass == nil)
        #expect(state.appearance == .light)
    }

    @Test func colorFilters() {
        #expect(PhysicalMapping.colorFilter(.init(enabled: false)) == ColorFilter.none)
        #expect(PhysicalMapping.colorFilter(.init(enabled: true, type: "grayscale")) == .grayscale)
        #expect(PhysicalMapping.colorFilter(.init(enabled: true)) == nil)
        #expect(PhysicalMapping.colorFilter(.init()) == nil)
    }

    @Test(arguments: [
        ("Large", ContentSize.large),
        ("Extra Small", .extraSmall),
        ("Extra Extra Extra Large", .extraExtraExtraLarge),
        ("Accessibility Medium", .accessibilityMedium),
        ("accessibility-extra-large", .accessibilityExtraLarge),
    ])
    func contentSizes(name: String, expected: ContentSize) {
        #expect(PhysicalMapping.contentSize(name) == expected)
    }

    @Test func unknownContentSize() {
        #expect(PhysicalMapping.contentSize("Enormous") == nil)
    }

    @Test func appearanceArguments() {
        #expect(PhysicalMapping.appearanceArguments(.appearance(.dark)) == ["--mode", "dark"])
        #expect(PhysicalMapping.appearanceArguments(.contentSize(.large)) == ["--text-size", "large"])
        #expect(
            PhysicalMapping.appearanceArguments(.contentSize(.accessibilityLarge))
                == ["--larger-accessibility-sizes", "on", "--text-size", "accessibility-large"]
        )
        #expect(PhysicalMapping.appearanceArguments(.increaseContrast(true)) == ["--increase-contrast", "on"])
        #expect(PhysicalMapping.appearanceArguments(.reduceMotion(false)) == ["--reduce-motion", "off"])
        #expect(PhysicalMapping.appearanceArguments(.reduceTransparency(true)) == ["--reduce-transparency", "on"])
        #expect(PhysicalMapping.appearanceArguments(.showBorders(true)) == ["--show-borders", "on"])
        #expect(PhysicalMapping.appearanceArguments(.liquidGlass(1.5)) == ["--liquid-glass-opacity", "1.0"])
        #expect(PhysicalMapping.appearanceArguments(.colorFilter(.none)) == ["--color-filter", "off"])
        #expect(
            PhysicalMapping.appearanceArguments(.colorFilter(.tritanopia))
                == ["--color-filter", "on", "--color-filter-type", "tritanopia"]
        )
        #expect(PhysicalMapping.appearanceArguments(.voiceOver(true)).isEmpty)
        #expect(PhysicalMapping.appearanceArguments(.volume(0.5)).isEmpty)
        #expect(PhysicalMapping.appearanceArguments(.slowAnimations(true)).isEmpty)
    }
}

@Suite("Crash reports")
struct ReportMappingTests {
    @Test func reportsFromListing() throws {
        let reports = PhysicalMapping.diagnosticReports(try Fixture.result("crash-logs", as: FilesResult.self))
        #expect(reports.allSatisfy { $0.dateIsEstimated == true })
        // The directory and notes.txt are left out; newest first.
        #expect(reports.map(\.name) == [
            "JetsamEvent-2026-11-21-080000.ips",
            "StoreApp-2026-11-20-101500.ips",
            "DevApp-2026-11-05-233749.ips",
            "ExcResource_Example-2026-11-01-120000.ips",
        ])
        #expect(reports.map(\.kind) == [.diagnostic, .hang, .crash, .diagnostic])
        #expect(reports.map(\.processName) == ["JetsamEvent", "StoreApp", "DevApp", "ExcResource_Example"])
        #expect(reports[2].id == "DevApp-2026-11-05-233749.ips")
        #expect(reports[2].date == Date(timeIntervalSince1970: 1_793_893_069))
    }

    @Test func kinds() {
        #expect(PhysicalMapping.reportKind(bugType: "309", name: "A.ips") == .crash)
        #expect(PhysicalMapping.reportKind(bugType: "109", name: "A.ips") == .crash)
        #expect(PhysicalMapping.reportKind(bugType: "288", name: "A.ips") == .hang)
        #expect(PhysicalMapping.reportKind(bugType: "298", name: "JetsamEvent.ips") == .diagnostic)
        #expect(PhysicalMapping.reportKind(bugType: "309", name: "A-2026-01-01-000000.hang.ips") == .hang)
        #expect(PhysicalMapping.reportKind(bugType: nil, name: "A.crash") == .crash)
        #expect(PhysicalMapping.reportKind(bugType: nil, name: "A.ips") == .diagnostic)
    }

    @Test func processNames() {
        #expect(PhysicalMapping.processName(fromReportName: "My App-2026-12-03-101500.ips") == "My App")
        #expect(PhysicalMapping.processName(fromReportName: "stacks+com.example-2026-12-03-101500.ips") == "stacks+com.example")
        #expect(PhysicalMapping.processName(fromReportName: "Plain.ips") == "Plain")
    }
}
