import CoreGraphics
import Darwin
import Foundation
import IOSurface
import TetherCore
import Testing

@testable import TetherAndroid

@Suite("ADB server client & device tracking")
struct AdbServerClientTests {
    @Test func parsesUSBWirelessAndUnavailableDevices() {
        let output = """
            R5CX401ABCD            device usb:1-1.2 product:q6qxxx model:SM_F956U1 device:q6q transport_id:4
            192.168.1.42:5555      device product:comet model:Pixel_9_Pro_Fold device:comet transport_id:7
            adb-R3CT12345-abc._adb-tls-connect._tcp device product:b6q model:SM_F741U1 device:b6q transport_id:9
            emulator-5554          device product:sdk_gphone64_arm64 model:sdk_gphone64_arm64 device:emu64a transport_id:1
            9A12345678             unauthorized usb:1-2 transport_id:5
            9B87654321             offline usb:1-3 transport_id:6
            """
        let devices = AdbTrackedDevice.parseList(output)
        #expect(devices.count == 6)

        #expect(devices[0].serial == "R5CX401ABCD")
        #expect(devices[0].state == .device)
        #expect(devices[0].connection == .usb)
        #expect(devices[0].model == "SM_F956U1")
        #expect(devices[0].deviceCodeName == "q6q")
        #expect(!devices[0].isEmulator)

        #expect(devices[1].serial == "192.168.1.42:5555")
        #expect(devices[1].connection == .wifi)
        #expect(devices[1].model == "Pixel_9_Pro_Fold")

        #expect(devices[2].connection == .wifi)
        #expect(devices[2].deviceCodeName == "b6q")

        #expect(devices[3].isEmulator)

        #expect(devices[4].state == .unauthorized)
        #expect(devices[5].state == .offline)
    }

    @Test func encodesSmartSocketLengthPrefixedRequests() {
        let data = AdbServerClient.encodeRequest("host:devices-l")
        #expect(String(data: data, encoding: .utf8) == "000ehost:devices-l")
    }

    @Test func readsDefaultPortFromEnvironment() {
        #expect(AdbServerClient.defaultPort(environment: [:]) == 5037)
        #expect(AdbServerClient.defaultPort(environment: ["ANDROID_ADB_SERVER_PORT": "5038"]) == 5038)
        #expect(AdbServerClient.defaultPort(environment: ["ANDROID_ADB_SERVER_PORT": "invalid"]) == 5037)
    }
}

@Suite("Physical Android device probing & descriptors")
struct AndroidPhysicalBackendTests {
    @Test func probesPixel9ProFold() {
        let output = """
            mfr=Google
            model=Pixel 9 Pro Fold
            dev=comet
            rel=15
            sdk=35
            ser=4815162342
            char=default
            hinge=true
            Physical size: 2076x2152
            Physical density: 420
            Supported states: [
              DeviceState{identifier=0, name='CLOSED', app_accessible=true},
              DeviceState{identifier=1, name='TENT', app_accessible=true},
              DeviceState{identifier=2, name='HALF_OPENED', app_accessible=true},
              DeviceState{identifier=3, name='OPENED', app_accessible=true},
            ]
            """
        let probed = AndroidPhysicalBackend.parseProbeOutput(output)
        #expect(probed.modelName == "Google Pixel 9 Pro Fold")
        #expect(probed.modelIdentifier == "comet")
        #expect(probed.osVersion == "15")
        #expect(probed.serialNumber == "4815162342")
        #expect(probed.formFactor == .foldable)
        #expect(probed.foldableSpec?.axis == .vertical)
        #expect(probed.foldableSpec?.deviceStateIDs[.closed] == 0)
        #expect(probed.foldableSpec?.deviceStateIDs[.halfOpen] == 2)
        #expect(probed.foldableSpec?.deviceStateIDs[.open] == 3)
    }

    @Test func probesClamshellFlipPhone() {
        let output = """
            mfr=samsung
            model=Galaxy Z Flip6
            dev=b6q
            rel=15
            sdk=35
            ser=R3CT0001
            char=default
            hinge=true
            Physical size: 1080x2640
            Physical density: 425
            """
        let probed = AndroidPhysicalBackend.parseProbeOutput(output)
        #expect(probed.formFactor == .flip)
        #expect(probed.foldableSpec?.axis == .horizontal)
    }

    @Test func probesTabletByCharacteristicsAndSmallestWidth() {
        let output = """
            mfr=Google
            model=Pixel Tablet
            dev=tangorpro
            rel=15
            sdk=35
            ser=TAB123
            char=tablet
            hinge=false
            Physical size: 2560x1600
            Physical density: 320
            """
        let probed = AndroidPhysicalBackend.parseProbeOutput(output)
        #expect(probed.formFactor == .tablet)
        #expect(probed.foldableSpec == nil)
    }

    @Test func unauthorizedAndOfflineProduceActionableReasons() {
        let unauth = AdbTrackedDevice(serial: "ABC", state: .unauthorized, usb: "1-1")
        let unauthDesc = AndroidPhysicalBackend.descriptor(for: unauth, probed: nil)
        #expect(unauthDesc.state == .unavailable)
        #expect(unauthDesc.kind == .physical)
        #expect(unauthDesc.platform == .android)
        #expect(unauthDesc.unavailabilityReason?.lowercased().contains("usb debugging") == true)

        let offline = AdbTrackedDevice(serial: "192.168.1.9:5555", state: .offline)
        let offlineDesc = AndroidPhysicalBackend.descriptor(for: offline, probed: nil)
        #expect(offlineDesc.state == .unavailable)
        #expect(offlineDesc.connection == .wifi)
        #expect(offlineDesc.unavailabilityReason?.lowercased().contains("offline") == true)
    }
}

@Suite("Android foldable specs, AVD templates & video framing")
struct AndroidFoldableTests {
    @Test func schedulingNeedsAHingeAndASecondDisplayOrRegion() throws {
        let config = [
            "hw.device.name": "pixel_9_pro_fold",
            "hw.display1.width": "1080", "hw.display1.height": "2424",
            "hw.sensor.hinge": "yes", "hw.sensor.hinge.count": "1",
        ]
        // Same marketing model and API version. Only one AVD has a real
        // hinge configuration. Do not infer features from the name.
        let root = URL(fileURLWithPath: "/synthetic")
        var avd = AVD(name: "Guest", iniURL: root, folderURL: root, config: config, systemImageURL: root)
        func reported(_ guest: AVD) -> DeviceDescriptor {
            AndroidBackend.descriptor(for: guest, emulator: nil, isBooted: false, isStarting: false)
        }
        let fold = reported(avd)
        let features = try #require(fold.inventoryCapabilities)
        #expect(features.isSuperset(of: [.foldable, .display, .uiTree, .logs, .rotation]))
        #expect(features.isDisjoint(with: [.location, .multiTouch, .emulatorEvents]))
        avd.config["hw.sensor.hinge"] = "no"
        let other = reported(avd)
        #expect(other.modelName == fold.modelName)
        #expect(other.osVersion == fold.osVersion)
        #expect(other.inventoryCapabilities == features.subtracting(.foldable))
        avd.config = ["hw.device.name": "pixel_9_pro_fold"]
        #expect(reported(avd).inventoryCapabilities == other.inventoryCapabilities)
        avd.config["hw.sensor.hinge"] = "yes"
        avd.config["hw.sensor.hinge.count"] = "1"
        #expect(reported(avd).inventoryCapabilities == other.inventoryCapabilities)
        avd.config["hw.displayRegion.0.1.width"] = "1080"
        avd.config["hw.displayRegion.0.1.height"] = "2268"
        #expect(reported(avd).inventoryCapabilities == features)
        avd.config["hw.displayRegion.0.1.width"] = "inf"
        #expect(reported(avd).inventoryCapabilities == other.inventoryCapabilities)
    }

    @Test func parsesDualDisplayPixelFoldConfig() {
        let config: [String: String] = [
            "hw.device.name": "pixel_9_pro_fold",
            "hw.lcd.width": "2076",
            "hw.lcd.height": "2152",
            "hw.lcd.density": "420",
            "hw.display1.width": "1080",
            "hw.display1.height": "2424",
            "hw.display1.density": "420",
            "hw.sensor.hinge": "yes",
            "hw.sensor.hinge.count": "1",
            "hw.sensor.hinge.type": "1",
            "hw.sensor.posture_list": "1, 2, 3",
            "hw.sensor.hinge_angles_posture_definitions": "0-30, 30-150, 150-180",
        ]
        let spec = AndroidFoldableSpec.fromAVDConfig(config)
        #expect(spec?.axis == .vertical)
        #expect(spec?.formFactor == .foldable)
        #expect(spec?.closedMaxAngle == 30)
        #expect(spec?.openMinAngle == 150)
        #expect(spec?.posture(forAngle: 0) == .closed)
        #expect(spec?.posture(forAngle: 110) == .halfOpen)
        #expect(spec?.posture(forAngle: 180) == .open)
        if case .dualDisplay(let inner, _, let cover, _) = spec?.layout {
            #expect(inner == CGSize(width: 2076, height: 2152))
            #expect(cover == CGSize(width: 1080, height: 2424))
        } else {
            Issue.record("Expected dualDisplay layout")
        }
    }

    @Test func doesNotReadTheFoldOfAnAVDWithoutAHingeSensorFromTheEmulator() async throws {
        // avdmanager writes the 7.6" book foldable profile with the hinge sensor off; its hinge
        // type is then the default 0, which does not make it a flip.
        let config: [String: String] = [
            "hw.device.name": "7.6in Foldable",
            "hw.lcd.width": "1768",
            "hw.lcd.height": "2208",
            "hw.lcd.density": "480",
            "hw.sensor.hinge": "no",
            "hw.sensor.hinge.count": "0",
            "hw.sensor.hinge.type": "0",
            "hw.displayRegion.0.1.xOffset": "0",
            "hw.displayRegion.0.1.yOffset": "0",
            "hw.displayRegion.0.1.width": "884",
            "hw.displayRegion.0.1.height": "2208",
        ]
        let spec = try #require(AndroidFoldableSpec.fromAVDConfig(config))
        #expect(!spec.hasHingeSensor)
        #expect(spec.usesDisplaySizeForPosture)
        #expect(spec.formFactor == .foldable)

        // Its hinge angle reads 0° however it is folded, and it keeps no posture: what the
        // emulator says is not read; the size of the display says whether it is folded.
        #expect(await AndroidSession.readFold(spec: spec, hingeAngle: { 0 }, posture: { .closed }) == nil)
        #expect(spec.isCoverSize(CGSize(width: 884, height: 2208), scale: 3))
        #expect(!spec.isCoverSize(CGSize(width: 1768, height: 2208), scale: 3))

        var dualDisplay = spec
        dualDisplay.layout = .dualDisplay(
            innerSize: CGSize(width: 2076, height: 2152), innerDensity: 420,
            coverSize: CGSize(width: 1080, height: 2424), coverDensity: 420)
        let open = await AndroidSession.readFold(spec: dualDisplay, hingeAngle: { 0 }, posture: { .open })
        #expect(open?.posture == .open)
        #expect(open?.angle == 180)

        var hinged = spec
        hinged.hasHingeSensor = true
        let read = await AndroidSession.readFold(spec: hinged, hingeAngle: { 100 }, posture: { .open })
        #expect(read?.posture == .halfOpen)
        #expect(read?.angle == 100)
        let fallback = await AndroidSession.readFold(spec: hinged, hingeAngle: { nil }, posture: { .closed })
        #expect(fallback?.posture == .closed)
    }

    @Test func parsesSubRegionFlipConfig() {
        let config: [String: String] = [
            "hw.device.name": "6.7in_foldable",
            "hw.lcd.width": "1080",
            "hw.lcd.height": "2636",
            "hw.lcd.density": "420",
            "hw.sensor.hinge": "yes",
            "hw.sensor.hinge.type": "0",
            "hw.displayRegion.0.1.xOffset": "0",
            "hw.displayRegion.0.1.yOffset": "1318",
            "hw.displayRegion.0.1.width": "1080",
            "hw.displayRegion.0.1.height": "1318",
        ]
        let spec = AndroidFoldableSpec.fromAVDConfig(config)
        #expect(spec?.axis == .horizontal)
        #expect(spec?.formFactor == .flip)
        if case .displayRegion(let full, _, let coverRegion) = spec?.layout {
            #expect(full == CGSize(width: 1080, height: 2636))
            #expect(coverRegion == CGRect(x: 0, y: 1318, width: 1080, height: 1318))
        } else {
            Issue.record("Expected displayRegion layout")
        }
    }

    @Test func generatesPixel9ProFoldAVDConfigWithCoverDisplayRegionAndHinge() throws {
        let profile = try #require(AndroidBackend.profiles.first { $0.template.id == "foldable-pixel" })
        let image35 = SystemImage(
            path: "system-images/android-35/google_apis/arm64-v8a/", apiLevel: 35,
            tag: "google_apis", tagDisplay: "Google APIs", abi: "arm64-v8a"
        )
        let cfg35 = AndroidAVDFiles.config(
            name: "Fold35", image: image35, width: profile.width, height: profile.height,
            density: profile.density, deviceName: profile.template.modelIdentifier ?? "pixel_9_pro_fold",
            foldable: profile.foldable
        )
        let props = AndroidParsing.properties(cfg35)
        #expect(props["hw.keyboard.lid"] == "yes")
        #expect(props["hw.display1.width"] == nil)
        let parsed35 = AndroidFoldableSpec.fromAVDConfig(props)
        if case .displayRegion(let full, _, let cover) = parsed35?.layout {
            #expect(full == CGSize(width: 2076, height: 2152))
            #expect(cover == CGRect(x: 0, y: 0, width: 1080, height: 2424))
        } else {
            Issue.record("Expected displayRegion layout for Pixel 9 Pro Fold AVD")
        }
    }

    @Test func parsesDeviceStatePrintOutput() {
        let supported = AndroidFoldableSpec.parseSupportedDeviceStates(
            """
            DeviceState{identifier=0, name='CLOSED'}
            DeviceState{identifier=1, name='HALF_OPENED'}
            DeviceState{identifier=2, name='OPENED'}
            """
        )
        #expect(supported == [.closed: 0, .halfOpen: 1, .open: 2])
        #expect(AndroidFoldableSpec.parseCurrentDeviceState("DeviceState{identifier=1, name='HALF_OPENED'}", supported: supported) == .halfOpen)
        #expect(AndroidFoldableSpec.parseCurrentDeviceState("0", supported: supported) == .closed)
    }

    @Test func agentPreservesLogicalAspectAndTouchBoundsAfterEncoderAlignment() {
        for (width, height, encoded) in [(2076, 2152, 1856), (1080, 2424, 856), (1038, 2152, 928)] {
            for rotation in 0...3 {
                let turned = rotation % 2 == 1
                let geometry = AndroidVideoDisplay.Geometry(
                    logicalWidth: turned ? height : width, logicalHeight: turned ? width : height,
                    videoWidth: turned ? 1920 : encoded, videoHeight: turned ? encoded : 1920,
                    densityDpi: 390, rotation: rotation, displayID: 0)
                let info = geometry.displayInfo
                #expect(info.pixelSize == CGSize(width: encoded, height: 1920))
                #expect(info.pointSize == CGSize(width: Double(width) / 2.4375, height: Double(height) / 2.4375))
            }
        }
    }

    @Test func regionFoldResizesOnlyWhenTheActiveScreenChanges() throws {
        let inner = CGSize(width: 2076, height: 2152)
        let cover = CGRect(x: 1038, y: 0, width: 1038, height: 2152)
        let probe = "Physical size: 2076x2152\nDeviceState{identifier=0, name='DEFAULT'}"
        var spec = AndroidFoldableSpec(
            axis: .vertical, layout: .displayRegion(fullSize: inner, density: 390, coverRegion: cover),
            deviceStateIDs: AndroidFoldableSpec.parseSupportedDeviceStates(probe))
        var region = try #require(AndroidRegionSize(spec: spec, probe: probe, currentSize: inner))
        #expect(region.command(showCover: false) == nil)
        #expect(region.command(showCover: spec.showsCover(atAngle: 0)) == "wm size 1038x2152")
        #expect(region.command(showCover: spec.showsCover(atAngle: 30)) == nil)
        #expect(region.command(showCover: spec.showsCover(atAngle: 90)) == "wm size reset")
        #expect(region.command(showCover: spec.showsCover(atAngle: 180)) == nil)
        #expect(spec.isCoverSize(cover.size, scale: 1))
        #expect(!spec.isCoverSize(inner, scale: 5))

        var reconnected = try #require(AndroidRegionSize(spec: spec, probe: probe + "\nOverride size: 1038x2152", currentSize: cover.size))
        #expect(reconnected.command(showCover: false) == "wm size reset")
        var custom = try #require(AndroidRegionSize(spec: spec, probe: probe + "\nOverride size: 1800x1900", currentSize: CGSize(width: 1800, height: 1900)))
        #expect(custom.command(showCover: true) == "wm size 1038x2152")
        #expect(custom.command(showCover: false) == "wm size 1800x1900")
        spec.deviceStateIDs = [.closed: 0, .open: 2]
        #expect(AndroidRegionSize(spec: spec, probe: probe, currentSize: inner) == nil)
        spec.deviceStateIDs = [:]
        spec.layout = .dualDisplay(innerSize: inner, innerDensity: 390, coverSize: cover.size, coverDensity: 390)
        #expect(AndroidRegionSize(spec: spec, probe: probe, currentSize: inner) == nil)
    }

    @Test func cropsSubRegionFromRGBAFrameIntoSurface() throws {
        // 4x4 RGBA image where pixel (x=2, y=1) is pure red (255, 0, 0, 255).
        var rgba = [UInt8](repeating: 0, count: 4 * 4 * 4)
        let idx = (1 * 4 + 2) * 4
        rgba[idx] = 255
        rgba[idx + 1] = 10
        rgba[idx + 2] = 20
        rgba[idx + 3] = 255

        let surface = try #require(IOSurface.picture(width: 2, height: 2))
        let scratch = UnsafeMutableRawPointer.allocate(byteCount: 4 * 4 * 4, alignment: 16)
        defer { scratch.deallocate() }

        let ok = rgba.withUnsafeBytes { bytes in
            AndroidDisplay.convertAndCrop(
                bytes.baseAddress!, width: 4, height: 4, clockwiseTurns: 0,
                cropX: 2, cropY: 1, into: surface, scratch: scratch
            )
        }
        #expect(ok)

        surface.lock(options: .readOnly, seed: nil)
        defer { surface.unlock(options: .readOnly, seed: nil) }
        let dst = surface.baseAddress.assumingMemoryBound(to: UInt8.self)
        // BGRA pixel at (0, 0) in the cropped 2x2 surface should be (B=20, G=10, R=255, A=255).
        #expect(dst[0] == 20)
        #expect(dst[1] == 10)
        #expect(dst[2] == 255)
        #expect(dst[3] == 255)
    }

    @Test func splitsAnnexBNALUnitsAndBuildsAVCCPayload() {
        let annexB = Data([
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1E,  // SPS (type 7)
            0x00, 0x00, 0x01, 0x68, 0xCE, 0x3C,              // PPS (type 8)
            0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84,        // IDR (type 5)
        ])
        let units = H264AnnexB.split(annexB)
        #expect(units.count == 3)
        #expect(units[0].type == 7)
        #expect(units[0].data == Data([0x67, 0x42, 0x00, 0x1E]))
        #expect(units[1].type == 8)
        #expect(units[1].data == Data([0x68, 0xCE, 0x3C]))
        #expect(units[2].type == 5)

        let avcc = H264AnnexB.avccPayload(from: [units[2]])
        #expect(avcc == Data([0x00, 0x00, 0x00, 0x03, 0x65, 0x88, 0x84]))
    }

    @Test func mapsHIDUsagesToAndroidKeycodes() {
        #expect(AndroidHIDKeyMap.androidKeyCode(for: HIDKey(0x04)) == 29)
        #expect(AndroidHIDKeyMap.androidKeyCode(for: .returnKey) == 66)
        #expect(AndroidHIDKeyMap.androidKeyCode(for: .deleteBackward) == 67)
        #expect(AndroidHIDKeyMap.androidKeyCode(for: .escape) == 111)
        #expect(AndroidHIDKeyMap.androidKeyCode(for: .upArrow) == 19)
    }

    @Test func decodesFoldedDisplayAndFloatsInProtobuf() {
        var folded = ProtoWriter()
        folded.varint(1, 1080)
        folded.varint(2, 2424)
        folded.varint(3, 0)
        folded.varint(4, 0)

        var format = ProtoWriter()
        format.varint(1, 1)  // RGBA8888
        format.varint(3, 2076)
        format.varint(4, 2152)
        format.varint(5, 0)  // display 0
        format.bytes(7, folded.data)

        var image = ProtoWriter()
        image.bytes(1, format.data)
        image.bytes(4, Data([1, 2, 3, 4]))

        let decoded = EmulatorController.Image(image.data)
        #expect(decoded.width == 2076)
        #expect(decoded.height == 2152)
        #expect(decoded.display == 0)
        #expect(decoded.foldedDisplay == EmulatorController.FoldedDisplay(width: 1080, height: 2424, xOffset: 0, yOffset: 0))

        // Packed floats in PhysicalModelValue.ParameterValue (field 1).
        var packed = Data()
        var angle: Float = 110.5
        withUnsafeBytes(of: &angle) { packed.append(contentsOf: $0) }
        var param = ProtoWriter()
        param.bytes(1, packed)
        let floats = ProtoReader.floats(param.data, field: 1)
        #expect(floats.count == 1)
        #expect(abs(floats[0] - 110.5) < 0.001)
    }
}

@Suite("Android App Actions & extended settings parsing")
struct AndroidAppActionsAndSettingsTests {
    @Test func mapsPrivacyPermissionsByAPILevel() {
        #expect(AndroidAppActions.androidPermissions(for: .photos, apiLevel: 35) == [
            "android.permission.READ_MEDIA_IMAGES",
            "android.permission.READ_MEDIA_VIDEO",
        ])
        #expect(AndroidAppActions.androidPermissions(for: .photos, apiLevel: 31) == [
            "android.permission.READ_EXTERNAL_STORAGE",
            "android.permission.WRITE_EXTERNAL_STORAGE",
        ])
        #expect(AndroidAppActions.androidPermissions(for: .location, apiLevel: 35)?.contains("android.permission.ACCESS_FINE_LOCATION") == true)
        #expect(AndroidAppActions.androidPermissions(for: .siri, apiLevel: 35) == nil)
    }

    @Test func formatsDemoModeClockAndCommands() {
        #expect(AndroidAppActions.demoClockHHMM(from: "9:41") == "0941")
        #expect(AndroidAppActions.demoClockHHMM(from: "2007-01-09T09:41:00Z") == "0941")
        #expect(AndroidAppActions.demoClockHHMM(from: "14:05") == "1405")

        let clean = AndroidAppActions.statusBarCommands(for: .clean)
        #expect(clean.contains { $0.contains("sysui_demo_allowed 1") })
        #expect(clean.contains { $0.contains("command enter") })
        #expect(clean.contains { $0.contains("command clock -e hhmm 0941") })
        #expect(clean.contains { $0.contains("command battery -e level 100") })

        let reset = AndroidAppActions.statusBarCommands(for: nil)
        #expect(reset == ["am broadcast -a com.android.systemui.demo -e command exit"])
    }

    @Test func sanitizesFriendlyDisplayNamesIntoAVDIDs() {
        #expect(AndroidAVDFiles.avdID(from: "Pixel 9 Pro Fold") == "Pixel_9_Pro_Fold")
        #expect(AndroidAVDFiles.avdID(from: "Pixel_9_API_35") == "Pixel_9_API_35")
        #expect(AndroidAVDFiles.avdID(from: "  .My Test-Phone 2. ") == "My_Test-Phone_2")
        #expect(AndroidAVDFiles.avdID(from: "   ") == nil)
        #expect(AndroidAVDFiles.avdID(from: "!!!") == nil)

        let image = SystemImage(
            path: "system-images/android-35/google_apis/arm64-v8a/", apiLevel: 35,
            tag: "google_apis", tagDisplay: "Google APIs", abi: "arm64-v8a"
        )
        let cfg = AndroidAVDFiles.config(
            name: "Pixel_9_Pro_Fold", displayName: "Pixel 9 Pro Fold",
            image: image, width: 2076, height: 2152, density: 390, deviceName: "pixel_9_pro_fold"
        )
        #expect(cfg.contains("AvdId=Pixel_9_Pro_Fold"))
        #expect(cfg.contains("avd.ini.displayname=Pixel 9 Pro Fold"))
    }

    @Test func encodesMmapTransportAndMapsSharedFrameBuffer() throws {
        let request = EmulatorController.imageFormatRequest(.rgba8888, display: 1, mmapPath: "/private/tmp/frame.rgb")
        #expect(ProtoReader.varint(request, field: 1) == 1)
        #expect(ProtoReader.varint(request, field: 5) == 1)
        let transport = try #require(ProtoReader.bytes(request, field: 6))
        #expect(ProtoReader.varint(transport, field: 1) == 1)
        #expect(ProtoReader.string(transport, field: 2) == "file:///private/tmp/frame.rgb")

        let buffer = try #require(MmapFrameBuffer.create(byteCount: 4096))
        let path = buffer.resolvedPath
        #expect(FileManager.default.fileExists(atPath: path))
        #expect(path.hasPrefix("/private/tmp/"))

        // Write a 2×2 RGBA frame into the mapped file in place (preserving file size) and verify
        // zero-copy readback + vImage conversion into an IOSurface.
        let handle = try FileHandle(forUpdating: URL(filePath: path))
        try handle.seek(toOffset: 0)
        try handle.write(contentsOf: Data([10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255]))
        try handle.close()
        let surface = try #require(IOSurface.picture(width: 2, height: 2))
        let scratch = FrameScratch(byteCount: 16)
        let converted = buffer.withBaseAddress { ptr -> Bool in
            guard let ptr else { return false }
            return scratch.withPointer { scratchPtr in
                AndroidDisplay.convert(ptr, width: 2, height: 2, clockwiseTurns: 0, into: surface, scratch: scratchPtr)
            }
        }
        #expect(converted)
        buffer.close()
        #expect(!FileManager.default.fileExists(atPath: path))
    }

    @Test func parsesDaltonizerVolumeLocaleAndFriendlyNames() {
        for filter in ColorFilter.allCases {
            let mode = AndroidParsing.daltonizerMode(for: filter)
            #expect(AndroidParsing.colorFilter(daltonizerEnabled: mode != nil, mode: mode) == filter)
        }
        #expect(AndroidParsing.colorFilter(daltonizerEnabled: false, mode: 0) == .none)

        let vol = AndroidParsing.mediaVolume("volume is 7 in range [0..15]")
        #expect(vol?.current == 7)
        #expect(vol?.max == 15)

        let localeOpts = AppLaunchOptions(arguments: ["-AppleLanguages", "(fr-FR)", "-AppleLocale", "fr_FR"])
        #expect(AndroidParsing.androidLocaleOverride(from: localeOpts) == "fr-FR")

        #expect(AndroidParsing.friendlyAppName(forPackage: "com.google.android.apps.maps") == "Maps")
        #expect(AndroidParsing.friendlyAppName(forPackage: "com.example.demo.android") == "Demo")
    }
}

@Suite("Creating an AVD")
struct AndroidAVDCreationTests {
    /// A made-up SDK with one native system image, and an empty AVD folder, in a temporary folder.
    private func makeSDK() throws -> (AndroidSDK, URL) {
        let base = FileManager.default.temporaryDirectory.appending(path: "AndroidAVDCreation-\(UUID().uuidString)")
        let image = base.appending(path: "sdk/system-images/android-35/google_apis/\(DeviceCatalog.androidSystemImageABI)")
        try FileManager.default.createDirectory(at: image, withIntermediateDirectories: true)
        try Data().write(to: image.appending(path: "system.img"))
        try "AndroidVersion.ApiLevel=35\nSystemImage.TagId=google_apis\nSystemImage.TagDisplay=Google APIs\nSystemImage.Abi=\(DeviceCatalog.androidSystemImageABI)\n"
            .write(to: image.appending(path: "source.properties"), atomically: true, encoding: .utf8)
        let avdHome = base.appending(path: "avd")
        try FileManager.default.createDirectory(at: avdHome, withIntermediateDirectories: true)
        return (AndroidSDK(root: base.appending(path: "sdk"), avdHome: avdHome), base)
    }

    @Test func aNewAVDIsMadeAndANameWithATakenAVDIDIsRefusedWithoutTouchingIt() async throws {
        let (sdk, base) = try makeSDK()
        defer { try? FileManager.default.removeItem(at: base) }
        let backend = AndroidBackend(sdk: sdk)
        let catalog = try await backend.catalog()
        let image = try #require(catalog.runtimes.first)
        #expect(image.id == "system-images/android-35/google_apis/\(DeviceCatalog.androidSystemImageABI)/")

        let created = try await backend.createDevice(name: "TetherTest Pixel", templateID: "pixel-9", runtimeID: image.id)
        #expect(created.id == DeviceID("TetherTest_Pixel"))
        #expect(created.kind == .emulator)
        let config = sdk.avdHome.appending(path: "TetherTest_Pixel.avd/config.ini")
        let before = try String(contentsOf: config, encoding: .utf8)

        // "TetherTest/Pixel" and "tethertest pixel" make the same AVD ID (the file system ignores case).
        for name in ["TetherTest/Pixel", "tethertest pixel"] {
            do {
                _ = try await backend.createDevice(name: name, templateID: "tablet", runtimeID: image.id)
                Issue.record("\(name) must be refused")
            } catch {
                #expect("\(error)".contains("already exists"), "\(error)")
            }
        }
        #expect(try String(contentsOf: config, encoding: .utf8) == before)

        do {
            _ = try await backend.createDevice(name: "Ωμέγα", templateID: "pixel-9", runtimeID: image.id)
            Issue.record("a name without a letter or digit must be refused")
        } catch {
            #expect("\(error)".contains("letter or digit"), "\(error)")
        }
    }

    @Test func renamingChangesOnlyTheDisplayNameAndKeepsTheAVDID() async throws {
        let (sdk, base) = try makeSDK()
        defer { try? FileManager.default.removeItem(at: base) }
        let backend = AndroidBackend(sdk: sdk)
        let image = try #require(try await backend.catalog().runtimes.first)
        let created = try await backend.createDevice(name: "TetherTest Pixel", templateID: "pixel-9", runtimeID: image.id)
        let config = sdk.avdHome.appending(path: "TetherTest_Pixel.avd/config.ini")
        let before = try String(contentsOf: config, encoding: .utf8)

        try await backend.renameDevice(created.id, to: "  Renamed Phone ")
        let after = try String(contentsOf: config, encoding: .utf8)
        // Read back from the files, as the device list does after a reload.
        let reloaded = try #require(sdk.avd(named: "TetherTest_Pixel"))
        #expect(reloaded.displayName == "Renamed Phone")
        #expect(reloaded.config["AvdId"] == "TetherTest_Pixel")
        #expect(FileManager.default.fileExists(atPath: sdk.avdHome.appending(path: "TetherTest_Pixel.ini").path))
        // Only the one line changed.
        let changed = zip(before.split(separator: "\n"), after.split(separator: "\n")).filter { $0 != $1 }
        #expect(changed.map(\.1) == ["avd.ini.displayname=Renamed Phone"])
        #expect(before.split(separator: "\n").count == after.split(separator: "\n").count)

        for bad in ["   ", "Two\nLines"] {
            await #expect(throws: DeviceError.self) { try await backend.renameDevice(created.id, to: bad) }
        }
        #expect(try String(contentsOf: config, encoding: .utf8) == after)
        await #expect(throws: DeviceError.self) { try await backend.renameDevice(DeviceID("Nope"), to: "X") }

        // Show in Finder reveals the .avd folder; an AVD that is not there has none.
        #expect(await backend.deviceFolder(created.id)?.standardizedFileURL.path
            == sdk.avdHome.appending(path: "TetherTest_Pixel.avd").standardizedFileURL.path)
        #expect(await backend.deviceFolder(DeviceID("Nope")) == nil)
    }

    @Test func aSettingIsReplacedInPlaceOrAppended() {
        let text = "AvdId=A\r\n# avd.ini.displayname=old comment\r\navd.ini.displayname = Old\r\nhw.lcd.width=1\r\n"
        #expect(
            AndroidAVDFiles.setting("avd.ini.displayname", to: "New", in: text)
                == "AvdId=A\r\n# avd.ini.displayname=old comment\r\navd.ini.displayname=New\r\nhw.lcd.width=1\r\n")
        #expect(AndroidAVDFiles.setting("avd.ini.displayname", to: "New", in: "AvdId=A\n") == "AvdId=A\navd.ini.displayname=New\n")
        #expect(AndroidAVDFiles.setting("avd.ini.displayname", to: "New", in: "") == "avd.ini.displayname=New\n")
    }

    @Test func emulatorPortChecksRefuseAnActiveListenerAndAllowItsClosedPort() throws {
        for value in [Int.min, -1, 0, 65536, Int.max] {
            #expect(!LoopbackSocket.canBind(port: value))
        }
        let listener = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        try #require(listener >= 0)
        var closed = false
        defer { if !closed { Darwin.close(listener) } }
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let listening = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { pointer in
                Darwin.bind(listener, pointer, length) == 0 && Darwin.listen(listener, 1) == 0
                    && getsockname(listener, pointer, &length) == 0
            }
        }
        try #require(listening)
        let port = Int(address.sin_port.bigEndian)
        #expect(!LoopbackSocket.canBind(port: port))
        let client = try LoopbackSocket(port: port)
        let peer = Darwin.accept(listener, nil, nil)
        try #require(peer >= 0)
        Darwin.close(peer)
        client.close()
        #expect(throws: CancellationError.self) { try client.write(Data([1])) }
        Darwin.close(listener)
        closed = true
        #expect(LoopbackSocket.canBind(port: port))
    }

    @Test func emulatorLaunchesKeepConsoleAdbAndGrpcPortsApart() throws {
        let candidates = [5554, 5556, 5558, 5560]
        let first = try AndroidBackend.LaunchPorts.select(consoles: candidates, grpcBase: nil, occupied: [], available: { _ in true })
        #expect(first.all == [5554, 5555, 8554])
        let second = try AndroidBackend.LaunchPorts.select(
            consoles: candidates, grpcBase: " 8554 ", occupied: Set(first.all), available: { ![5557, 8556].contains($0) })
        #expect(second.all == [5558, 5559, 8558])
        let third = try AndroidBackend.LaunchPorts.select(
            consoles: candidates, grpcBase: "5555", occupied: Set(first.all + second.all), available: { _ in true })
        #expect(third.all == [5556, 5557, 5563])
        let odd = try AndroidBackend.LaunchPorts.select(
            consoles: [5600], grpcBase: "10001", occupied: [10001], available: { $0 != 10003 })
        #expect(odd.all == [5600, 5601, 10005])
    }

    /// `tether serve --android-grpc-port`: a port of the range it begins, or none.
    @Test func aGivenGRPCPortBeginsARange() throws {
        let first = try AndroidBackend.LaunchPorts.select(
            consoles: [5554, 5556], grpcBase: "8554", grpcPort: 9000, occupied: [], available: { _ in true })
        #expect(first.all == [5554, 5555, 9000])
        // The next emulator gets the next port, and one that another program has is passed over.
        let second = try AndroidBackend.LaunchPorts.select(
            consoles: [5554, 5556], grpcBase: nil, grpcPort: 9000, occupied: Set(first.all), available: { $0 != 9002 })
        #expect(second.all == [5556, 5557, 9004])
        // One port for each emulator that can run, and no port beside them.
        let range = Array(AndroidBackend.LaunchPorts.range(from: 9000))
        #expect(range.count == 16 && range.last == 9030)
        #expect(Array(AndroidBackend.LaunchPorts.range(from: 65533)) == [65533, 65535])
        let refused = #expect(throws: DeviceError.self) {
            try AndroidBackend.LaunchPorts.select(
                consoles: [5554], grpcBase: nil, grpcPort: 9000, occupied: Set(range), available: { _ in true })
        }
        #expect(refused?.localizedDescription.contains("9000 to 9030") == true)
        // The console and adb ports keep clear of it.
        let shared = try AndroidBackend.LaunchPorts.select(
            consoles: [5554, 5556], grpcBase: nil, grpcPort: 5555, occupied: [], available: { _ in true })
        #expect(shared.all == [5556, 5557, 5555])
    }

    @Test func dnsServersReachTheEmulator() {
        let plain = AndroidBackend.emulatorArguments(avdName: "Test_Pixel", consolePort: 5554, grpcPort: 8554, coldBoot: false)
        #expect(!plain.contains("-dns-server"))
        let arguments = AndroidBackend.emulatorArguments(
            avdName: "Test_Pixel", consolePort: 5554, grpcPort: 8554, coldBoot: false, dnsServers: ["192.0.2.53", "192.0.2.54"])
        #expect(arguments == plain + ["-dns-server", "192.0.2.53,192.0.2.54"])
    }

    @Test func emulatorLaunchRejectsInvalidPortsAndExhaustionInsteadOfReusingABusyPort() throws {
        for value in ["", "0", "not a port", "1023", "65536", "-1", "99999999999999999999999999"] {
            #expect(throws: DeviceError.self) {
                try AndroidBackend.LaunchPorts.select(consoles: [5554], grpcBase: value, occupied: [], available: { _ in true })
            }
        }
        #expect(throws: DeviceError.self) {
            try AndroidBackend.LaunchPorts.select(consoles: [Int.min, 0, 65535, Int.max], grpcBase: nil, occupied: [], available: { _ in true })
        }
        #expect(throws: DeviceError.self) {
            try AndroidBackend.LaunchPorts.select(consoles: [5554], grpcBase: nil, occupied: [5555], available: { _ in true })
        }
        #expect(throws: DeviceError.self) {
            try AndroidBackend.LaunchPorts.select(consoles: [5554], grpcBase: "65535", occupied: [65535], available: { _ in true })
        }
        let last = try AndroidBackend.LaunchPorts.select(consoles: [5554], grpcBase: "65535", occupied: [], available: { _ in true })
        #expect(last.grpc == 65535)
        var attempted = [Int]()
        #expect(throws: DeviceError.self) {
            try AndroidBackend.LaunchPorts.select(consoles: [5554], grpcBase: "9000", occupied: []) { port in
                if port < 9000 { return true }
                attempted.append(port)
                return false
            }
        }
        #expect(attempted == Array(stride(from: 9000, through: 9100, by: 2)))
    }

    @Test func aColdBootPassesNoSnapshotLoadAndAPlainBootDoesNot() {
        let plain = AndroidBackend.emulatorArguments(avdName: "TetherTest_Pixel", consolePort: 5600, grpcPort: 8600, coldBoot: false)
        #expect(plain == [
            "-avd", "TetherTest_Pixel", "-no-window", "-no-audio", "-no-boot-anim",
            "-port", "5600", "-grpc", "8600", "-grpc-use-token",
        ])
        let cold = AndroidBackend.emulatorArguments(avdName: "TetherTest_Pixel", consolePort: 5600, grpcPort: 8600, coldBoot: true)
        #expect(cold == plain + ["-no-snapshot-load"])
        // Never the flags that would throw the saved state away or skip saving it.
        #expect(!cold.contains("-no-snapshot") && !cold.contains("-no-snapshot-save") && !cold.contains("-wipe-data"))
    }

    @Test func anApprovedEraseCannotFollowTheNameToAnotherAVDWithoutARefresh() async throws {
        let (sdk, base) = try makeSDK()
        let files = FileManager.default
        defer { try? files.removeItem(at: base) }
        let backend = AndroidBackend(sdk: sdk)
        let image = try #require(try await backend.catalog().runtimes.first)
        let created = try await backend.createDevice(
            name: "TetherTest Reviewed", templateID: "pixel-9", runtimeID: image.id)
        let id = created.id
        let registry = DeviceRegistry(backends: [backend])
        _ = await registry.refresh()
        let approved = try #require(await registry.reviewDevices().first { $0.device.id == id })
        #expect(approved.device.state == .shutdown)
        let generation = try #require(approved.device.emulatorGeneration)
        let folder = sdk.avdHome.appending(path: "TetherTest_Reviewed.avd")
        let old = base.appending(path: "original.avd")
        let data = folder.appending(path: "userdata-qemu.img")
        try Data("original".utf8).write(to: data)

        // The user is answering the prompt. The pointer, name and config
        // stay identical, and the registry receives no new inventory.
        try files.moveItem(at: folder, to: old)
        try files.copyItem(at: old, to: folder)
        try Data("replacement".utf8).write(to: data)
        #expect(AVD.generation(of: folder) != generation)
        #expect(approved.current())
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.wipeDeviceData(id, reviewRegistration: approved.registration)
        }
        #expect(try Data(contentsOf: data) == Data("replacement".utf8))
        #expect(approved.current())
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.deleteDevice(id, reviewRegistration: approved.registration)
        }
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.shutdown(id, reviewRegistration: approved.registration)
        }
        #expect(approved.current())
        // Failure recovery must not boot the replacement either. The fixture
        // SDK has no executable emulator.
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.boot(id, reviewRegistration: approved.registration)
        }
        #expect(try Data(contentsOf: data) == Data("replacement".utf8))
        #expect(try Data(contentsOf: old.appending(path: "userdata-qemu.img")) == Data("original".utf8))

        _ = await registry.refresh()
        let fresh = try #require(await registry.reviewDevices().first { $0.device.id == id })
        #expect(fresh.registration != approved.registration)
        try await registry.wipeDeviceData(id, reviewRegistration: fresh.registration)
        #expect(!files.fileExists(atPath: data.path))
        #expect(files.fileExists(atPath: folder.appending(path: "config.ini").path))
        try await registry.deleteDevice(id, reviewRegistration: fresh.registration)
        #expect(!files.fileExists(atPath: folder.path))
        #expect(try Data(contentsOf: old.appending(path: "userdata-qemu.img")) == Data("original".utf8))
    }

    @Test func wipingRemovesTheDataImagesAndSnapshotsAndNothingElse() async throws {
        let (sdk, base) = try makeSDK()
        defer { try? FileManager.default.removeItem(at: base) }
        let backend = AndroidBackend(sdk: sdk)
        let image = try #require(try await backend.catalog().runtimes.first)
        let created = try await backend.createDevice(name: "TetherTest Pixel", templateID: "pixel-9", runtimeID: image.id)
        let folder = sdk.avdHome.appending(path: "TetherTest_Pixel.avd")
        let fileManager = FileManager.default
        // What a booted AVD folder holds.
        let wiped = [
            "cache.img", "cache.img.qcow2", "encryptionkey.img", "encryptionkey.img.qcow2", "userdata-qemu.img",
            "userdata-qemu.img.qcow2",
        ]
        let kept = ["config.ini", "hardware-qemu.ini", "emu-launch-params.txt", "sdcard.img", "userdata.img", "quickbootChoice.ini"]
        for name in wiped + kept where name != "config.ini" {
            try Data("x".utf8).write(to: folder.appending(path: name))
        }
        try fileManager.createDirectory(at: folder.appending(path: "snapshots/default_boot"), withIntermediateDirectories: true)
        try Data("ram".utf8).write(to: folder.appending(path: "snapshots/default_boot/ram.bin"))
        let config = try String(contentsOf: folder.appending(path: "config.ini"), encoding: .utf8)

        try await backend.wipeDeviceData(created.id)
        let left = Set(try fileManager.contentsOfDirectory(atPath: folder.path))
        #expect(left == Set(kept))
        #expect(try String(contentsOf: folder.appending(path: "config.ini"), encoding: .utf8) == config)
        #expect(sdk.avd(named: "TetherTest_Pixel")?.displayName == "TetherTest Pixel")
        // Wiping again finds nothing to remove and is fine.
        try await backend.wipeDeviceData(created.id)
        await #expect(throws: DeviceError.self) { try await backend.wipeDeviceData(DeviceID("Nope")) }
    }

    @Test func theWipedFilesAreOnlyTheDataImagesAndSnapshots() {
        let names = [
            "snapshots", "userdata-qemu.img", "userdata-qemu.img.qcow2", "cache.img", "cache.img.qcow2", "encryptionkey.img",
            "config.ini", "userdata.img", "sdcard.img", "userdata-qemu.imgx", "snapshots.ini", "hardware-qemu.ini.lock",
        ]
        #expect(AndroidAVDFiles.wipedFiles(in: names) == [
            "cache.img", "cache.img.qcow2", "encryptionkey.img", "snapshots", "userdata-qemu.img", "userdata-qemu.img.qcow2",
        ])
    }
}
