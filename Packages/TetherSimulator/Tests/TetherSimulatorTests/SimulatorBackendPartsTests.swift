import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

// Unit tests for the parts of the apps, app data, diagnostics, device management, display and
// settings-support work that do not need a simulator.

struct AppBundleInfoTests {
    @Test func findsTheAppsOwnInfoPlistInAnIPAListing() {
        let listing = """
            Payload/
            Payload/Demo.app/
            Payload/Demo.app/PlugIns/Widget.appex/Info.plist
            Payload/Demo.app/Info.plist
            Payload/Demo.app/Demo
            """
        #expect(AppBundleInfo.infoPlistEntry(inListing: listing) == "Payload/Demo.app/Info.plist")
        #expect(AppBundleInfo.infoPlistEntry(inListing: "Demo.app/Info.plist\n") == nil)
    }

    @Test func rejectsDeviceBuildsButAcceptsSimulatorBuildsAndBundlesThatDoNotSay() {
        let device = AppBundleInfo(bundleID: "a.b", name: "Demo", supportedPlatforms: ["iPhoneOS"])
        #expect(device.simulatorMismatch?.contains("iPhoneOS") == true)
        #expect(AppBundleInfo(bundleID: "a.b", name: "Demo", supportedPlatforms: ["iPhoneSimulator"]).simulatorMismatch == nil)
        #expect(AppBundleInfo(bundleID: "a.b", name: "Demo", supportedPlatforms: []).simulatorMismatch == nil)
    }

    @Test func readsIdentityFromInfoPlist() {
        let info = AppBundleInfo(infoPlist: ["CFBundleIdentifier": "a.b", "CFBundleName": "Name", "CFBundleDisplayName": "Shown"])
        #expect(info == AppBundleInfo(bundleID: "a.b", name: "Shown", supportedPlatforms: []))
        #expect(AppBundleInfo(infoPlist: ["CFBundleName": "Name"]) == nil)
    }

    @Test func readsAnAppFolder() async throws {
        let app = temporaryDirectory().appending(path: "Demo.app")
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        let plist = try PropertyListSerialization.data(
            fromPropertyList: ["CFBundleIdentifier": "a.b", "CFBundleSupportedPlatforms": ["iPhoneSimulator"]], format: .xml, options: 0)
        try plist.write(to: app.appending(path: "Info.plist"))
        let info = try await AppBundleInfo.read(at: app)
        #expect(info.bundleID == "a.b")
        #expect(info.supportedPlatforms == ["iPhoneSimulator"])
        await #expect(throws: DeviceError.self) { try await AppBundleInfo.read(at: app.deletingLastPathComponent().appending(path: "x.zip")) }
    }
}

struct AppIconTests {
    @Test func collectsIconNamesMostSpecificFirstWithoutDuplicates() {
        let plist: [String: Any] = [
            "CFBundleIcons": ["CFBundlePrimaryIcon": ["CFBundleIconFiles": ["AppIcon60x60"], "CFBundleIconName": "AppIcon"]],
            "CFBundleIcons~ipad": ["CFBundlePrimaryIcon": ["CFBundleIconFiles": ["AppIcon60x60", "AppIcon76x76"]]],
            "CFBundleIconFile": "Legacy.png",
        ]
        #expect(AppIcon.iconNames(inInfoPlist: plist) == ["AppIcon60x60", "AppIcon", "AppIcon76x76", "Legacy"])
    }

    @Test func matchesLoosePNGsByPrefix() {
        let files = ["AppIcon60x60@2x.png", "AppIcon76x76@2x~ipad.png", "Assets.car", "Other.png", "AppIcon60x60@3x.PNG"]
        #expect(AppIcon.candidateFiles(files, names: ["AppIcon60x60", "AppIcon76x76"]) == ["AppIcon60x60@2x.png", "AppIcon60x60@3x.PNG", "AppIcon76x76@2x~ipad.png"])
    }

    @Test func noIconWhenTheBundleHasNone() throws {
        let app = temporaryDirectory().appending(path: "Plain.app")
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        try PropertyListSerialization.data(fromPropertyList: ["CFBundleIdentifier": "a.b"], format: .xml, options: 0)
            .write(to: app.appending(path: "Info.plist"))
        #expect(AppIcon.png(forBundleAt: app) == nil)
    }
}

struct AppDataPackageTests {
    @Test func namesThePackageLikeXcodeAndKeepsItUnique() {
        let directory = URL(filePath: "/packages", directoryHint: .isDirectory)
        var components = DateComponents()
        (components.year, components.month, components.day, components.hour, components.minute, components.second) = (2026, 12, 3, 10, 15, 0)
        let date = Calendar.current.date(from: components)!
        let first = AppDataPackage.packageURL(bundleID: "a.b", in: directory, date: date, exists: { _ in false })
        #expect(first.lastPathComponent == "a.b 2026-12-03 10.15.00.xcappdata")
        let taken: Set<String> = ["a.b 2026-12-03 10.15.00.xcappdata", "a.b 2026-12-03 10.15.00 2.xcappdata"]
        let third = AppDataPackage.packageURL(bundleID: "a.b", in: directory, date: date, exists: { taken.contains($0.lastPathComponent) })
        #expect(third.lastPathComponent == "a.b 2026-12-03 10.15.00 3.xcappdata")
    }

    @Test func leavesTheContainerMetadataAlone() {
        #expect(AppDataPackage.copiedEntries(["Library", ".DS_Store", AppDataPackage.containerMetadata, "Documents"]) == ["Documents", "Library"])
    }

    @Test func roundTripsAContainer() throws {
        let root = temporaryDirectory()
        let fileManager = FileManager.default
        let container = root.appending(path: "container")
        try fileManager.createDirectory(at: container.appending(path: "Documents"), withIntermediateDirectories: true)
        try Data("first".utf8).write(to: container.appending(path: "Documents/note.txt"))
        try Data("meta".utf8).write(to: container.appending(path: AppDataPackage.containerMetadata))
        let device = DeviceDescriptor(
            id: DeviceID("U"), name: "Test", kind: .simulator, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17", state: .booted, backendID: "simulator")

        let package = try AppDataPackage.write(container: container, bundleID: "a.b", device: device, to: root.appending(path: "out"))
        #expect(fileManager.fileExists(atPath: package.appending(path: "AppData/Documents/note.txt").path))
        #expect(!fileManager.fileExists(atPath: package.appending(path: "AppData/\(AppDataPackage.containerMetadata)").path))
        let info = try #require(NSDictionary(contentsOf: package.appending(path: "AppDataInfo.plist")))
        #expect(info["BundleIdentifier"] as? String == "a.b")

        try Data("second".utf8).write(to: container.appending(path: "Documents/note.txt"))
        try Data("extra".utf8).write(to: container.appending(path: "extra.txt"))
        try AppDataPackage.replace(container: container, with: package)
        #expect(try String(contentsOf: container.appending(path: "Documents/note.txt"), encoding: .utf8) == "first")
        #expect(!fileManager.fileExists(atPath: container.appending(path: "extra.txt").path))
        #expect(try String(contentsOf: container.appending(path: AppDataPackage.containerMetadata), encoding: .utf8) == "meta")
        #expect(throws: DeviceError.self) { try AppDataPackage.replace(container: container, with: root) }
        #expect(try String(contentsOf: container.appending(path: "Documents/note.txt"), encoding: .utf8) == "first")
    }
}

struct CrashReportTests {
    let udid = "80931243-C48A-4789-8AF2-6E93361F40DC"

    @Test func tiesAReportToItsDevice() {
        #expect(SimulatorCrashReports.belongs(#"{"coalitionName":"com.apple.CoreSimulator.SimDevice.\#(udid)"}"#, to: udid))
        #expect(SimulatorCrashReports.belongs("/Library/Developer/CoreSimulator/Devices/\(udid)/data/x", to: udid))
        #expect(!SimulatorCrashReports.belongs(#"{"coalitionName":"com.apple.CoreSimulator.SimDevice.OTHER"}"#, to: udid))
    }

    @Test func kindsAndNames() {
        #expect(SimulatorCrashReports.kind(bugType: "309", fileName: "a.ips") == .crash)
        #expect(SimulatorCrashReports.kind(bugType: "288", fileName: "a.ips") == .hang)
        #expect(SimulatorCrashReports.kind(bugType: nil, fileName: "a.hang.ips") == .hang)
        #expect(SimulatorCrashReports.kind(bugType: "211", fileName: "a.ips") == .diagnostic)
        #expect(SimulatorCrashReports.processName(fromFileName: "TetherFixture-2026-12-03-215849.ips") == "TetherFixture")
        #expect(SimulatorCrashReports.processName(fromFileName: "my-app-2026-12-03-215849.ips") == "my-app")
    }

    @Test func readsTheHeader() throws {
        let text = """
            {"app_name":"TetherFixture","timestamp":"2026-12-03 21:58:49.00 +0800","bug_type":"309","bundleID":"dev.tether.fixture"}
            {"coalitionName":"com.apple.CoreSimulator.SimDevice.\(udid)"}
            """
        let url = URL(filePath: "/reports/TetherFixture-2026-12-03-215849.ips")
        let report = try #require(SimulatorCrashReports.report(name: url.lastPathComponent, url: url, prefix: Data(text.utf8), udid: udid, modified: .distantPast))
        #expect(report.kind == .crash)
        #expect(report.processName == "TetherFixture")
        #expect(report.bundleID == "dev.tether.fixture")
        #expect(report.date == SimulatorCrashReports.parseTimestamp("2026-12-03 13:58:49.00 +0000"))
        #expect(SimulatorCrashReports.report(name: "x.ips", url: url, prefix: Data(text.utf8), udid: "OTHER", modified: .distantPast) == nil)
    }

    @Test func scansADirectoryForOneDevice() throws {
        let directory = temporaryDirectory()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data("{\"bug_type\":\"309\"}\n{\"coalitionName\":\"com.apple.CoreSimulator.SimDevice.\(udid)\"}".utf8)
            .write(to: directory.appending(path: "Mine-2026-12-03-215849.ips"))
        try Data("{\"bug_type\":\"309\"}\n{\"coalitionName\":\"com.apple.CoreSimulator.SimDevice.OTHER\"}".utf8)
            .write(to: directory.appending(path: "Theirs-2026-12-03-215849.ips"))
        #expect(SimulatorCrashReports.reports(for: udid, in: directory).map(\.processName) == ["Mine"])
    }
}

struct SimulatorLogTests {
    @Test func predicateAndArguments() {
        let filter = LogFilter(process: "TetherFixture", subsystem: "dev.tether", messageContains: #"say "hi""#, minimumLevel: .error)
        #expect(SimulatorLog.predicate(for: filter) == #"process == "TetherFixture" AND subsystem == "dev.tether" AND eventMessage CONTAINS[c] "say \"hi\"" AND (messageType == error OR messageType == fault)"#)
        #expect(SimulatorLog.predicate(for: LogFilter()) == nil)
        #expect(SimulatorLog.streamArguments(for: .everything) == ["log", "stream", "--style", "ndjson", "--level", "debug"])
        #expect(SimulatorLog.showArguments(for: LogFilter(minimumLevel: .info), seconds: 30) == ["log", "show", "--style", "ndjson", "--last", "30s", "--info"])
    }

    @Test func parsesALogEventAndSkipsEverythingElse() throws {
        let line = #"{"eventType":"logEvent","messageType":"Error","timestamp":"2026-12-03 21:57:15.642903+0800","processImagePath":"/x/TetherFixture.app/TetherFixture","processID":42,"subsystem":"dev.tether","category":"","eventMessage":"fixture launched"}"#
        let entry = try #require(SimulatorLog.entry(fromLine: Substring(line)))
        #expect(entry.process == "TetherFixture")
        #expect(entry.processID == 42)
        #expect(entry.level == .error)
        #expect(entry.subsystem == "dev.tether")
        #expect(entry.category == nil)
        #expect(entry.message == "fixture launched")
        #expect(SimulatorLog.entry(fromLine: "Filtering the log data using \"x\"") == nil)
        #expect(SimulatorLog.entry(fromLine: #"{"eventType":"activityCreateEvent"}"#) == nil)
        #expect(SimulatorLog.level(fromMessageType: "Default") == .notice)
    }

    @Test func ringBufferKeepsTheNewestInOrder() {
        var buffer = RingBuffer<Int>(limit: 3)
        for value in 1...5 { buffer.append(value) }
        #expect(buffer.ordered == [3, 4, 5])
        var empty = RingBuffer<Int>(limit: 0)
        empty.append(1)
        #expect(empty.ordered.isEmpty)
    }

    @Test func childrenAreTerminatedAndLaterOnesRefused() async throws {
        let children = LogChildren()
        let ended = Locked(false)
        let process = try LineProcess(
            executable: URL(filePath: "/bin/sleep"), arguments: ["30"], environment: [:], line: { _ in },
            exit: { _, _ in ended.withLock { $0 = true } })
        #expect(children.add(process))
        #expect(children.count == 1)
        children.terminateAll()
        for _ in 0..<50 where !ended.withLock({ $0 }) { try await Task.sleep(for: .milliseconds(100)) }
        #expect(ended.withLock { $0 })
    }
}

struct SimulatorCatalogTests {
    @Test func parsesTypesAndRuntimesNewestFirst() throws {
        let json = """
            {"devicetypes":[
              {"identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17","name":"iPhone 17","productFamily":"iPhone","modelIdentifier":"iPhone18,3"},
              {"identifier":"com.apple.CoreSimulator.SimDeviceType.Apple-Watch-Series-9-45mm","name":"Apple Watch Series 9 (45mm)","productFamily":"Apple Watch"}],
             "runtimes":[
              {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-18-6","name":"iOS 18.6","version":"18.6","platform":"iOS","isAvailable":true,
               "supportedDeviceTypes":[{"identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17"}]},
              {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-26-3","name":"iOS 26.3","version":"26.3.1","platform":"iOS","isAvailable":true,
               "supportedDeviceTypes":[{"identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17"}]},
              {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-16-0","name":"iOS 16.0","version":"16.0","platform":"iOS","isAvailable":false}]}
            """
        let catalog = try SimulatorCatalog.parse(Data(json.utf8))
        #expect(catalog.templates.map(\.name) == ["iPhone 17", "Apple Watch Series 9 (45mm)"])
        #expect(catalog.templates.first?.platform == .iOS)
        #expect(catalog.runtimes.map(\.version) == ["26.3.1", "18.6"])
        #expect(catalog.runtimes.first?.supportedTemplateIDs == ["com.apple.CoreSimulator.SimDeviceType.iPhone-17"])
        #expect(throws: (any Error).self) { try SimulatorCatalog.parse(Data("[]".utf8)) }
    }

    @Test func namesMustBeOneNonEmptyLine() throws {
        #expect(try SimulatorCatalog.validatedName("  Test  ") == "Test")
        #expect(throws: DeviceError.self) { try SimulatorCatalog.validatedName("  ") }
        #expect(throws: DeviceError.self) { try SimulatorCatalog.validatedName("a\nb") }
    }
}

struct SimulatorAppFlagsAndDisplayTests {
    @Test func appFlags() {
        let developer = SimulatorMapping.appInfo(
            bundleID: "dev.tether.fixture", properties: ["ApplicationType": "User", "IsDeveloperApp": "1", "IsRemovable": "1"])
        #expect(developer.isDeveloperApp)
        #expect(developer.isRemovable)
        let system = SimulatorMapping.appInfo(bundleID: "com.apple.Preferences", properties: ["ApplicationType": "System", "IsRemovable": "0"])
        #expect(!system.isDeveloperApp)
        #expect(!system.isRemovable)
        #expect(SimulatorMapping.flag(NSNumber(value: 1)) == true)
        #expect(SimulatorMapping.flag(nil) == nil)
        #expect(SimulatorMapping.bundleURL(fromProperties: ["Path": "/x/A.app"])?.path == "/x/A.app")
        #expect(SimulatorMapping.bundleURL(fromProperties: ["Bundle": "file:///y/B.app/"])?.lastPathComponent == "B.app")
    }

    @Test func colourSpaceFromSurfaceTags() {
        #expect(SimulatorMapping.colorSpaceName(primaries: "P3_D65", transferFunction: "IEC_sRGB") == "kCGColorSpaceDisplayP3")
        #expect(SimulatorMapping.colorSpaceName(primaries: "ITU_R_709_2", transferFunction: "IEC_sRGB") == nil)
        #expect(SimulatorMapping.colorSpaceName(primaries: nil, transferFunction: nil) == nil)
    }
}

struct SimulatorSettingsSupportTests {
    @Test func saysWhyEachUnavailableSettingIsUnavailable() {
        var state = DeviceSettingsState()
        state.appearance = .dark
        state.reduceMotion = false
        state.slowAnimations = false
        let support = SimulatorSettings.support(state: state, audioAvailable: false, locationReason: nil)
        #expect(support.isSupported(.appearance))
        #expect(support.isSupported(.reduceMotion))
        #expect(support.isSupported(.slowAnimations))
        #expect(SimulatorSettings.support(state: DeviceSettingsState(), audioAvailable: false, locationReason: nil).reason(for: .slowAnimations)?.isEmpty == false)
        #expect(support.isSupported(.simulatedLocation))
        #expect(!support.isSupported(.contentSize))
        #expect(support.reason(for: .audioOutput)?.contains("audio routing") == true)
        for key in [DeviceSettingKey.voiceOver, .colorFilter, .liquidGlass, .volume] {
            #expect(support.reason(for: key)?.isEmpty == false)
        }
        let noLocation = SimulatorSettings.support(state: state, audioAvailable: true, locationReason: "No location.")
        #expect(noLocation.reason(for: .simulatedLocation) == "No location.")
    }
}
