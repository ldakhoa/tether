import CoreGraphics
import Foundation
import ImageIO
import IOSurface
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

    /// Xcode builds a binary Info.plist, so an `.ipa` must be read as bytes.
    @Test func readsABinaryInfoPlistInAnIPA() async throws {
        let folder = temporaryDirectory()
        let app = folder.appending(path: "Payload/Demo.app")
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        try PropertyListSerialization.data(
            fromPropertyList: [
                "CFBundleIdentifier": "a.b", "CFBundleSupportedPlatforms": ["iPhoneSimulator"],
                // Long enough that its length is stored in bytes that are not text.
                "CFBundleName": String(repeating: "n", count: 200),
            ], format: .binary, options: 0
        ).write(to: app.appending(path: "Info.plist"))
        let ipa = folder.appending(path: "Demo.ipa")
        let zip = Process()
        zip.executableURL = URL(filePath: "/usr/bin/zip")
        zip.currentDirectoryURL = folder
        zip.arguments = ["-qr", ipa.path, "Payload"]
        try zip.run()
        zip.waitUntilExit()
        #expect(zip.terminationStatus == 0)

        let info = try await AppBundleInfo.read(at: ipa)
        #expect(info.bundleID == "a.b")
        #expect(info.supportedPlatforms == ["iPhoneSimulator"])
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

    @Test func anIconIsReadFromTheBundleAndNeverThroughALinkInIt() throws {
        let folder = temporaryDirectory()
        let app = folder.appending(path: "Real.app"), outside = folder.appending(path: "outside")
        for one in [app, outside] { try FileManager.default.createDirectory(at: one, withIntermediateDirectories: true) }
        let plist = try PropertyListSerialization.data(fromPropertyList: ["CFBundleIconFiles": ["AppIcon"]], format: .xml, options: 0)
        let png = try #require(Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="))
        try plist.write(to: outside.appending(path: "Info.plist"))
        try png.write(to: outside.appending(path: "secret.png"))
        let info = app.appending(path: "Info.plist"), icon = app.appending(path: "AppIcon.png")

        try plist.write(to: info)
        try png.write(to: icon)
        #expect(AppIcon.png(forBundleAt: app) != nil)
        // A device set on another disk is reached through a link, and that is fine.
        let alias = folder.appending(path: "Alias.app")
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: app)
        #expect(AppIcon.png(forBundleAt: alias) != nil)

        try FileManager.default.removeItem(at: icon)
        try FileManager.default.createSymbolicLink(at: icon, withDestinationURL: outside.appending(path: "secret.png"))
        #expect(AppIcon.png(forBundleAt: app) == nil)
        try FileManager.default.removeItem(at: icon)
        try png.write(to: icon)
        try FileManager.default.removeItem(at: info)
        try FileManager.default.createSymbolicLink(at: info, withDestinationURL: outside.appending(path: "Info.plist"))
        #expect(AppIcon.png(forBundleAt: app) == nil)
        // A pipe would keep the reader waiting for a writer.
        try FileManager.default.removeItem(at: info)
        try #require(mkfifo(info.path, 0o600) == 0)
        #expect(AppIcon.png(forBundleAt: app) == nil)
    }

    @Test func whetherAnAppIsHiddenIsNeverReadThroughALink() throws {
        let folder = temporaryDirectory().resolvingSymlinksInPath()
        let plist = try PropertyListSerialization.data(fromPropertyList: ["SBAppTags": ["hidden"]], format: .xml, options: 0)
        for (name, linked) in [("Plain.app", false), ("Linked.app", true)] {
            let app = folder.appending(path: name), info = app.appending(path: "Info.plist")
            try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
            let file = linked ? folder.appending(path: "outside.plist") : info
            try plist.write(to: file)
            if linked { try FileManager.default.createSymbolicLink(at: info, withDestinationURL: file) }
            #expect(SimulatorSession.isHiddenApplication(executable: app.path + "/App") == !linked)
        }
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
        #expect(report.dateIsEstimated != true)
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
        #expect(SimulatorCrashReports.reports(for: udid, in: directory).first?.dateIsEstimated == true)
        #expect(SimulatorCrashReports.reports(for: udid, in: directory).map(\.processName) == ["Mine"])
    }

    /// The bytes are searched before a report is decoded, so whatever `belongs` accepts in the
    /// decoded text has to be found in the bytes.
    @Test func looksForTheDeviceInTheBytes() throws {
        let marker = "com.apple.CoreSimulator.SimDevice.\(udid)"
        let invalid = Data([0xFF, 0xC3, 0x28, 0xE2, 0x82])
        let url = URL(filePath: "/reports/x.ips")
        func found(_ data: Data) -> Bool {
            SimulatorCrashReports.mentions(udid, in: data)
                && SimulatorCrashReports.report(name: "x.ips", url: url, prefix: data, udid: udid, modified: .distantPast) != nil
        }
        #expect(found(Data(marker.utf8)))
        #expect(found(invalid + Data(marker.utf8) + invalid))
        #expect(found(Data("/CoreSimulator/Devices/\(udid)/data".utf8)))
        #expect(!SimulatorCrashReports.mentions(udid, in: Data()))
        #expect(!SimulatorCrashReports.mentions(udid, in: Data(marker.lowercased().utf8)))
        #expect(!SimulatorCrashReports.mentions(udid, in: Data(marker.dropLast().utf8)))
        // The identifier alone is not enough: `belongs` still decides.
        #expect(SimulatorCrashReports.mentions(udid, in: Data(udid.utf8)))
        #expect(!found(Data(udid.utf8)))
    }

    @Test func readsOnlyTheStartOfAReport() throws {
        let directory = temporaryDirectory()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let marker = "com.apple.CoreSimulator.SimDevice.\(udid)"
        let header = "{\"bug_type\":\"309\"}\n"
        func write(_ name: String, markerEndsAt end: Int) throws {
            let padding = String(repeating: " ", count: end - header.utf8.count - marker.utf8.count)
            try Data((header + padding + marker).utf8).write(to: directory.appending(path: name))
        }
        try write("Within-2026-12-03-215849.ips", markerEndsAt: SimulatorCrashReports.scanLength)
        try write("Cut-2026-12-03-215849.ips", markerEndsAt: SimulatorCrashReports.scanLength + 1)
        #expect(SimulatorCrashReports.reports(for: udid, in: directory).map(\.processName) == ["Within"])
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
        #expect(entry.dateIsEstimated != true)
        #expect(SimulatorLog.entry(fromLine: #"{"eventType":"logEvent"}"#)?.dateIsEstimated == true)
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

    @Test func readsATimestampOfAnotherShape() {
        #expect(SimulatorLog.parseTimestamp("2026-12-03 21:57:15.642+0800") == SimulatorLog.parseTimestamp("2026-12-03 21:57:15.642000+0800"))
        #expect(SimulatorLog.parseTimestamp("2026-12-03 21:57:15.642000+08:00") != nil)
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

    @Test func everyPhoneAndPadARuntimeSupportsCouldBeMade() throws {
        let type = "com.apple.CoreSimulator.SimDeviceType."
        let json = """
            {"devicetypes":[
              {"identifier":"\(type)iPhone-17","name":"iPhone 17","productFamily":"iPhone","bundlePath":"/types/one"},
              {"identifier":"\(type)iPhone-Two","name":"iPhone Two","productFamily":"iPhone","bundlePath":"/types/two"},
              {"identifier":"\(type)iPad-mini","name":"iPad mini","productFamily":"iPad"},
              {"identifier":"\(type)Apple-Watch","name":"Apple Watch","productFamily":"Apple Watch"}],
             "runtimes":[
              {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-26-3","name":"iOS 26.3","version":"26.3.1","platform":"iOS","isAvailable":true,
               "supportedArchitectures":["arm64"],
               "supportedDeviceTypes":[{"identifier":"\(type)iPhone-17"},{"identifier":"\(type)iPhone-Two"},{"identifier":"\(type)iPad-mini"}]},
              {"identifier":"com.apple.CoreSimulator.SimRuntime.watchOS-26-0","name":"watchOS 26.0","version":"26.0","platform":"watchOS","isAvailable":true,
               "supportedDeviceTypes":[{"identifier":"\(type)Apple-Watch"}]}]}
            """
        let found = try SimulatorCatalog.blueprints(Data(json.utf8), metal: true) { $0 == "/types/two" ? 2 : 1 }
        #expect(Set(found.map(\.modelName)) == ["iPhone 17", "iPhone Two", "iPad mini"])
        let phone = try #require(found.first { $0.modelName == "iPhone 17" })
        #expect(phone.templateID == type + "iPhone-17")
        #expect(phone.runtimeID == "com.apple.CoreSimulator.SimRuntime.iOS-26-3")
        #expect(phone.osVersion == "26.3.1")
        #expect(phone.facts.architectures == ["arm64"])
        #expect(phone.facts.metal && phone.facts.form == .phone)
        #expect(phone.capabilities == SimulatorMapping.inventoryCapabilities(for: .iOS))
        #expect(found.first { $0.modelName == "iPhone Two" }?.facts.form != .phone)
        #expect(found.first { $0.modelName == "iPad mini" }?.platform == .iPadOS)
        #expect(SimulatorCatalog.integratedScreens(bundlePath: "/nowhere") == 0)
    }

    @Test func everyPhoneAndPadSaysWhichSystemsItCouldRun() throws {
        let type = "com.apple.CoreSimulator.SimDeviceType."
        let json = """
            {"devicetypes":[
              {"identifier":"\(type)iPhone-17","name":"iPhone 17","productFamily":"iPhone","bundlePath":"/types/one",
               "minRuntimeVersionString":"26.0.0","maxRuntimeVersionString":"65535.255.255"},
              {"identifier":"\(type)iPad-Old","name":"iPad Old","productFamily":"iPad","bundlePath":"/types/one",
               "minRuntimeVersionString":"15.0.0","maxRuntimeVersionString":"18.99.0"},
              {"identifier":"\(type)Apple-Watch","name":"Apple Watch","productFamily":"Apple Watch"}],
             "runtimes":[]}
            """
        #expect(try SimulatorCatalog.blueprints(Data(json.utf8), metal: true) { _ in 1 }.isEmpty)
        let found = try SimulatorCatalog.models(Data(json.utf8), metal: true) { _ in 1 }
        #expect(found.map(\.modelName) == ["iPhone 17", "iPad Old"])
        #expect(found.map(\.systems) == [.init(oldest: "26.0.0"), .init(oldest: "15.0.0", newest: "18.99.0")])
        #expect(found.map(\.facts.form) == [.phone, .tablet])
        #expect(found.allSatisfy { $0.runtimeID.isEmpty && $0.osVersion.isEmpty && $0.facts.architectures.count == 1 })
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
        // The simulator's ordinary framebuffer tag says Display P3 but holds sRGB bytes, so it
        // reads as sRGB (nil). Every other tag still means what it says.
        #expect(SimulatorMapping.colorSpaceName(primaries: "P3_D65", transferFunction: "IEC_sRGB") == nil)
        #expect(SimulatorMapping.colorSpaceName(primaries: "P3_D65", transferFunction: nil) == nil)
        #expect(SimulatorMapping.colorSpaceName(primaries: "P3_D65", transferFunction: "Linear") == CGColorSpace.linearDisplayP3 as String)
        #expect(SimulatorMapping.colorSpaceName(primaries: "P3_D65", transferFunction: "ITU_R_2100_PQ") == CGColorSpace.displayP3_PQ as String)
        #expect(SimulatorMapping.colorSpaceName(primaries: "P3_D65", transferFunction: "ITU_R_2100_HLG") == CGColorSpace.displayP3_HLG as String)
        #expect(SimulatorMapping.colorSpaceName(primaries: "ITU_R_2020", transferFunction: "ITU_R_2100_PQ") == CGColorSpace.itur_2100_PQ as String)
        #expect(SimulatorMapping.colorSpaceName(primaries: "ITU_R_2020", transferFunction: "IEC_sRGB") == CGColorSpace.itur_2020 as String)
        #expect(SimulatorMapping.colorSpaceName(primaries: "ITU_R_709_2", transferFunction: "Linear") == CGColorSpace.linearSRGB as String)
        #expect(SimulatorMapping.colorSpaceName(primaries: "ITU_R_709_2", transferFunction: "IEC_sRGB") == nil)
        #expect(SimulatorMapping.colorSpaceName(primaries: nil, transferFunction: nil) == nil)
    }

    /// A surface tagged the way the simulator tags its framebuffer, holding the sRGB bytes of
    /// system blue (#0088FF).
    private func simulatorFramebuffer() throws -> IOSurface {
        let surface = try #require(IOSurface(properties: [
            .width: 4, .height: 4, .bytesPerElement: 4, .bytesPerRow: 64, .pixelFormat: 0x4247_5241,  // 'BGRA'
        ]))
        surface.lock(options: [], seed: nil)
        for index in 0..<16 {
            let pixel = surface.baseAddress + (index / 4) * surface.bytesPerRow + (index % 4) * 4
            pixel.storeBytes(of: 255, toByteOffset: 0, as: UInt8.self)  // blue
            pixel.storeBytes(of: 136, toByteOffset: 1, as: UInt8.self)  // green
            pixel.storeBytes(of: 0, toByteOffset: 2, as: UInt8.self)  // red
            pixel.storeBytes(of: 255, toByteOffset: 3, as: UInt8.self)
        }
        surface.unlock(options: [], seed: nil)
        let ref = unsafeBitCast(surface, to: IOSurfaceRef.self)
        IOSurfaceSetValue(ref, "IOSurfaceColorPrimaries" as CFString, "P3_D65" as CFString)
        IOSurfaceSetValue(ref, "IOSurfaceTransferFunction" as CFString, "IEC_sRGB" as CFString)
        return surface
    }

    @Test func aFramebufferWithTheSimulatorsTagIsSRGBAndItsScreenshotKeepsTheBytes() throws {
        let surface = try simulatorFramebuffer()
        let name = SimulatorDisplay.colorSpaceName(of: surface)
        #expect(name == nil)
        let info = DisplayInfo(pixelSize: CGSize(width: 4, height: 4), scale: 1, colorSpaceName: name)
        let screenshot = try Screenshot(surface: surface, scale: 1, colorSpace: info.colorSpace)
        #expect(screenshot.image.colorSpace?.name == CGColorSpace.sRGB)
        // The same bytes `simctl io screenshot` stores as sRGB, not converted.
        var pixel = [UInt8](repeating: 0, count: 4)
        let context = try #require(CGContext(
            data: &pixel, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.draw(screenshot.image, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        #expect(Array(pixel[0..<3]) == [0, 136, 255])
        // Encoded, the file says sRGB as well.
        let source = try #require(CGImageSourceCreateWithData(try screenshot.encoded() as CFData, nil))
        let decoded = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
        #expect(decoded.colorSpace?.name == CGColorSpace.sRGB)
    }
}

struct SimulatorSettingsSupportTests {
    @Test func saysWhyEachUnavailableSettingIsUnavailable() {
        var state = DeviceSettingsState()
        state.appearance = .dark
        state.reduceMotion = false
        state.slowAnimations = false
        let support = SimulatorSettings.support(state: state, audioAvailable: false, volumeAvailable: true, locationReason: nil)
        #expect(support.isSupported(.appearance))
        #expect(support.isSupported(.reduceMotion))
        #expect(support.isSupported(.slowAnimations))
        #expect(SimulatorSettings.support(state: DeviceSettingsState(), audioAvailable: false, volumeAvailable: true, locationReason: nil).reason(for: .slowAnimations)?.isEmpty == false)
        #expect(support.isSupported(.simulatedLocation))
        #expect(!support.isSupported(.contentSize))
        #expect(support.reason(for: .audioOutput)?.contains("audio routing") == true)
        for key in [DeviceSettingKey.voiceOver, .colorFilter, .liquidGlass, .volume] {
            #expect(support.reason(for: key)?.isEmpty == false)
        }
        let noLocation = SimulatorSettings.support(state: state, audioAvailable: true, volumeAvailable: true, locationReason: "No location.")
        #expect(noLocation.reason(for: .simulatedLocation) == "No location.")
        // A simulator has no network of its own, whatever could be read, and says so.
        #expect(support.reason(for: .airplaneMode) == SimulatorSettings.noAirplaneModeReason)
    }

    @Test func glassIsSupportedWhenXcodeReportsIt() {
        let state = DeviceSettingsState(liquidGlass: 0, liquidGlassControl: .clearOrTinted)
        #expect(SimulatorSettings.support(state: state, audioAvailable: false, volumeAvailable: true, locationReason: nil).isSupported(.liquidGlass))
        #expect(state.applying(.liquidGlass(0.7)).liquidGlass == 1)
        #expect(state.applying(.liquidGlass(0.3)).liquidGlass == 0)
    }
}

struct SimulatorKeyTypingTests {
    @Test func keepsTheUSKeyboardRouteInTheSandbox() throws {
        let sandbox: DeviceCapabilities = [.keyboard, .sandboxed]
        #expect(try SimulatorSession.keystrokes(for: "1234", capabilities: sandbox).count == 4)
        #expect(throws: DeviceError.operationFailed("Typing with keys enters US keyboard characters only. The simulator sandbox blocks direct typing. If no apps are enabled for direct typing on this Mac, try auto without clear to paste.")) {
            _ = try SimulatorSession.keystrokes(for: "đổi", capabilities: sandbox)
        }
        #expect(throws: DeviceError.operationFailed("Typing with keys enters US keyboard characters only. Use auto typing for this text.")) {
            _ = try SimulatorSession.keystrokes(for: "đổi", capabilities: [.keyboard])
        }
    }
}

struct TypingPauseTests {
    private func pauses(_ text: String) throws -> [Int: Duration] {
        let strokes = try #require(USKeyboardLayout.keystrokes(for: text))
        return Dictionary(uniqueKeysWithValues: strokes.indices.compactMap { index in
            SimulatorSession.submitPause(before: index, in: strokes).map { (index, $0) }
        })
    }

    @Test func waitsBeforeAClosingReturnForAsLongAsTheTextNeeds() throws {
        #expect(try pauses("example.com\n") == [11: .milliseconds(1100)])
        #expect(try pauses("go\n") == [2: .milliseconds(500)])
        #expect(try pauses(String(repeating: "a", count: 200) + "\n") == [200: .seconds(5)])
        #expect(try pauses("done\n\n") == [4: .milliseconds(500)])
    }

    @Test func waitsBeforeEveryTabButNotAtALineBreak() throws {
        #expect(try pauses("someone\tsecret\n") == [7: .milliseconds(700), 14: .milliseconds(600)])
        #expect(try pauses("first line\nsecond line").isEmpty)
        #expect(try pauses("\nexample.com").isEmpty)
    }
}
