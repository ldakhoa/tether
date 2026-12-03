import CoreGraphics
import Foundation
import TetherCore
import Testing

@testable import TetherPhysical

@Suite("Driver protocol")
struct DriverProtocolTests {
    @Test func readyLine() throws {
        let line = #"2026-12-03 10:00:00.000 xctest[42:7] TETHER-DRIVER-READY {"version":1,"port":8123,"addresses":["192.0.2.4","fe80::1%en0"]}"#
        let ready = try #require(ReadyLine.parse(line))
        #expect(ready.version == DriverWire.version)
        #expect(ready.port == 8123)
        #expect(ready.addresses == ["192.0.2.4", "fe80::1%en0"])
        #expect(ReadyLine.parse("Test Suite 'All tests' started") == nil)
        #expect(ReadyLine.parse("TETHER-DRIVER-READY {broken") == nil)

        let watcher = ReadyLine()
        watcher.consider("noise")
        #expect(watcher.value == nil)
        watcher.consider(line)
        #expect(watcher.value?.port == 8123)
    }

    @Test func wireRoundTrip() throws {
        let node = DriverWire.Node(
            role: "Button", identifier: "ok", label: "OK", value: nil, title: nil, placeholder: nil,
            frame: [1, 2, 3, 4], isEnabled: true, isSelected: false, hasFocus: false, children: []
        )
        let tree = DriverWire.TreeResult(bundleID: "com.example", root: node)
        let decoded = try JSONDecoder().decode(DriverWire.TreeResult.self, from: JSONEncoder().encode(tree))
        #expect(decoded == tree)

        // Defaults keep old requests decodable on both sides.
        let tap = try JSONDecoder().decode(DriverWire.Tap.self, from: Data(#"{"point":{"x":1,"y":2},"count":2}"#.utf8))
        #expect(tap.count == 2)
    }

    @Test func pathsAreUnique() {
        #expect(Set(DriverWire.Path.allCases.map(\.rawValue)).count == DriverWire.Path.allCases.count)
    }

    @Test func completeResponses() {
        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 10\r\n\r\n"
        #expect(!DriverClient.isCompleteResponse(Data("HTTP/1.1 200 OK\r\n".utf8)))
        #expect(!DriverClient.isCompleteResponse(Data((head + "{\"a\":").utf8)))
        #expect(DriverClient.isCompleteResponse(Data((head + "{\"a\":true}").utf8)))
        // Header names are case-insensitive.
        #expect(DriverClient.isCompleteResponse(Data("HTTP/1.1 204 No Content\r\ncontent-length: 0\r\n\r\n".utf8)))
    }

    @Test func parseResponse() throws {
        let raw = "HTTP/1.1 422 Unprocessable\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}extra"
        let response = try DriverClient.parseResponse(Data(raw.utf8))
        #expect(response.status == 422)
        #expect(response.contentType == "application/json")
        #expect(response.body == Data("{}".utf8))
    }

    @Test func badResponses() {
        #expect(throws: DriverUnreachable.self) { try DriverClient.parseResponse(Data()) }
        #expect(throws: DriverUnreachable.self) { try DriverClient.parseResponse(Data("garbage\r\n\r\n".utf8)) }
    }

    @Test func addresses() {
        let candidates = DriverAddresses.candidates(
            from: ["192.0.2.4", "fe80::abcd%en2", "::1", "fe80::1%lo0", "2001:db8::5", "192.0.2.4"],
            macInterfaces: ["en0", "anpi0"]
        )
        #expect(candidates == ["192.0.2.4", "2001:db8::5", "fe80::abcd%en0", "fe80::abcd%anpi0"])
    }

    @Test func tokensAreLongAndDifferent() {
        let first = DriverManager.makeToken()
        let second = DriverManager.makeToken()
        #expect(first != second)
        #expect(first.count >= 32)
        #expect(first.allSatisfy { $0.isHexDigit })
    }

    @Test func errorLines() {
        let log = "line 1\nfoo.swift:3: error: bad\nline 3\nerror: also bad\n"
        #expect(DriverManager.lastErrorLines(log) == "foo.swift:3: error: bad\nerror: also bad")
        #expect(DriverManager.lastErrorLines("a\nb\nc\nd\ne\nf") == "b\nc\nd\ne\nf")
    }

    @Test func startFailuresSayWhatToDo() {
        // What xcodebuild printed on a real iPhone when the passcode request went unanswered.
        let cancelled = """
            Testing failed:
            \tTetherDriverUITests-Runner (61037) encountered an error (The test runner failed to initialize for UI testing. (Underlying Error: Authentication cancelled.))
            ** TEST EXECUTE FAILED **
            """
        #expect(DriverManager.startFailureAdvice(cancelled)?.contains("Enable UI Automation") == true)
        // The same request left unanswered: what the runner logged on a real iPhone a minute in.
        let unanswered = """
            TetherDriverUITests-Runner[62017:12832280] [Default] Failed to initialize for UI testing: Error Domain=com.apple.dt.XCTest.XCTFuture Code=1000 "Timed out while enabling automation mode."
            """
        #expect(DriverManager.startFailureAdvice(unanswered)?.contains("Enable UI Automation") == true)
        // The watcher keeps the first failure it sees and ignores ordinary lines.
        let watcher = StartFailureLine()
        watcher.consider("Testing started")
        #expect(watcher.advice == nil)
        watcher.consider(unanswered)
        watcher.consider("its profile has not been explicitly trusted by the user")
        #expect(watcher.advice?.contains("Enable UI Automation") == true)
        let untrusted = "its profile has not been explicitly trusted by the user"
        #expect(DriverManager.startFailureAdvice(untrusted)?.contains("Trust") == true)
        #expect(DriverManager.startFailureAdvice("error: build input file cannot be found") == nil)
    }
}

@Suite("Driver configuration")
struct DriverConfigurationTests {
    private let project = URL(filePath: "/tmp/TetherDriver.xcodeproj")
    private let derived = URL(filePath: "/tmp/DerivedData")

    @Test func simulatorNeedsNoTeam() throws {
        let configuration = DriverConfiguration(projectURL: project, derivedDataURL: derived)
        let settings = try configuration.buildSettings(for: DriverDestination(udid: "SIM", isSimulator: true))
        #expect(settings == ["CODE_SIGN_IDENTITY=-", "CODE_SIGN_STYLE=Manual", "DEVELOPMENT_TEAM="])
    }

    @Test func deviceNeedsATeam() throws {
        let configuration = DriverConfiguration(projectURL: project, derivedDataURL: derived)
        #expect(throws: DeviceError.self) { try configuration.buildSettings(for: DriverDestination(udid: "DEV", isSimulator: false)) }

        let signed = DriverConfiguration(projectURL: project, derivedDataURL: derived, developmentTeam: "TEAMID0000", bundlePrefix: "com.example.tether")
        let settings = try signed.buildSettings(for: DriverDestination(udid: "DEV", isSimulator: false))
        #expect(settings == ["TETHER_BUNDLE_PREFIX=com.example.tether", "DEVELOPMENT_TEAM=TEAMID0000", "CODE_SIGN_STYLE=Automatic"])
    }

    @Test func fromEnvironment() {
        let configuration = DriverConfiguration.fromEnvironment([
            DriverConfiguration.teamVariable: "TEAMID0000",
            DriverConfiguration.bundlePrefixVariable: "",
            DriverConfiguration.projectVariable: "/tmp/Other.xcodeproj",
        ])
        #expect(configuration.developmentTeam == "TEAMID0000")
        #expect(configuration.bundlePrefix == nil)
        #expect(configuration.projectURL.path == "/tmp/Other.xcodeproj")
        #expect(DriverConfiguration.fromEnvironment([:]).developmentTeam == nil)
    }

    @Test func defaultProjectIsInThePackage() {
        #expect(FileManager.default.fileExists(atPath: DriverConfiguration.defaultProjectURL.appending(path: "project.pbxproj").path))
    }

    @Test func destinations() {
        #expect(DriverDestination(udid: "A", isSimulator: true).xcodebuildDestination == "platform=iOS Simulator,id=A")
        #expect(DriverDestination(udid: "B", isSimulator: false).xcodebuildDestination == "platform=iOS,id=B")
        #expect(DriverDestination(udid: "B", isSimulator: false).sdkSuffix == "iphoneos")
    }

    @Test func newestTestRunPerSDK() throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-tests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        func write(_ name: String, age: TimeInterval) throws {
            let url = directory.appending(path: name)
            try Data().write(to: url)
            try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -age)], ofItemAtPath: url.path)
        }
        try write("TetherDriver_TetherDriver_iphonesimulator26.0-arm64.xctestrun", age: 100)
        try write("TetherDriver_TetherDriver_iphonesimulator27.2-arm64.xctestrun", age: 10)
        try write("TetherDriver_TetherDriver_iphoneos27.2-arm64.xctestrun", age: 1)
        try write("notes.txt", age: 0)
        #expect(DriverManager.newestTestRun(in: directory, sdk: "iphonesimulator")?.lastPathComponent == "TetherDriver_TetherDriver_iphonesimulator27.2-arm64.xctestrun")
        #expect(DriverManager.newestTestRun(in: directory, sdk: "iphoneos")?.lastPathComponent == "TetherDriver_TetherDriver_iphoneos27.2-arm64.xctestrun")
        #expect(DriverManager.newestTestRun(in: directory.appending(path: "missing"), sdk: "iphoneos") == nil)
    }
}

@Suite("Touch replay")
struct DriverInputTests {
    private func track(_ points: [(Double, Double, Double)]) -> DriverInput.Track {
        let start = ContinuousClock.now
        var track = DriverInput.Track()
        for (x, y, seconds) in points {
            track.points.append(CGPoint(x: x, y: y))
            track.times.append(start + .milliseconds(Int64(seconds * 1000)))
        }
        track.ended = true
        return track
    }

    @Test func shortTouchIsATap() {
        #expect(DriverInput.gesture(for: [0: track([(10, 10, 0), (12, 11, 0.1)])]) == .tap(CGPoint(x: 10, y: 10)))
    }

    @Test func longTouchIsAPress() {
        #expect(DriverInput.gesture(for: [0: track([(10, 10, 0), (10, 10, 1.2)])]) == .press(CGPoint(x: 10, y: 10), seconds: 1.2))
    }

    @Test func movingTouchIsADrag() throws {
        let gesture = DriverInput.gesture(for: [0: track([(100, 500, 0), (100, 300, 0.1), (100, 100, 0.2)])])
        guard case .drag(let drag) = gesture else {
            Issue.record("Expected a drag, got \(String(describing: gesture))")
            return
        }
        #expect(drag.points == [DriverWire.Point(x: 100, y: 500), DriverWire.Point(x: 100, y: 100)])
        #expect(drag.pressSeconds == 0)
        #expect(abs(drag.velocity - 2000) < 1)
    }

    @Test func holdThenMoveKeepsTheHold() throws {
        let gesture = DriverInput.gesture(for: [0: track([(100, 100, 0), (102, 101, 0.8), (100, 400, 1.3)])])
        guard case .drag(let drag) = gesture else {
            Issue.record("Expected a drag, got \(String(describing: gesture))")
            return
        }
        #expect(abs(drag.pressSeconds - 0.8) < 0.001)
    }

    @Test func twoFingersPinch() throws {
        let a = track([(100, 100, 0), (50, 50, 0.5)])
        let b = track([(200, 200, 0), (250, 250, 0.5)])
        guard case .pinch(let pinch) = DriverInput.gesture(for: [0: a, 1: b]) else {
            Issue.record("Expected a pinch")
            return
        }
        #expect(pinch.point == DriverWire.Point(x: 150, y: 150))
        #expect(abs(pinch.scale - 2) < 0.001)
        #expect(abs(pinch.velocity - 2) < 0.001)
    }

    @Test func cancelledOrEmptyTouchesAreDropped() {
        var cancelled = track([(1, 1, 0)])
        cancelled.cancelled = true
        #expect(DriverInput.gesture(for: [0: cancelled]) == nil)
        #expect(DriverInput.gesture(for: [:]) == nil)
    }

    @Test func keys() throws {
        #expect(DriverInput.keyName(.returnKey) == "\r")
        #expect(DriverInput.keyName(.deleteBackward) == "\u{8}")
        #expect(DriverInput.keyName(.upArrow) == "\u{F700}")
        let a = try #require(USKeyboardLayout.keystroke(for: "a"))
        #expect(DriverInput.keyName(a.key) == "a")
        let slash = try #require(USKeyboardLayout.keystroke(for: "/"))
        #expect(DriverInput.keyName(slash.key) == "/")
        #expect(DriverInput.modifierNames([.command, .shift]) == ["shift", "command"])
    }

    @Test func treeNodesBecomeElements() {
        let child = DriverWire.Node(
            role: "TextField", identifier: nil, label: nil, value: nil, title: "Name", placeholder: "Your name",
            frame: [10, 20, 100, 30], isEnabled: true, isSelected: true, hasFocus: true, children: []
        )
        let root = DriverWire.Node(
            role: "Application", identifier: nil, label: "App", value: nil, title: nil, placeholder: nil,
            frame: [], isEnabled: true, isSelected: false, hasFocus: false, children: [child]
        )
        let element = DriverInput.element(from: root)
        #expect(element.frame == .zero)
        let field = element.children[0]
        #expect(field.label == "Name")
        #expect(field.value == "Your name")
        #expect(field.frame == CGRect(x: 10, y: 20, width: 100, height: 30))
        #expect(field.traits == ["selected", "focused"])
    }
}

@Suite("Location and logs")
struct SessionHelperTests {
    @Test func routeFile() throws {
        let route = LocationRoute(waypoints: [GeoLocation(latitude: 1, longitude: 2), GeoLocation(latitude: 3, longitude: 4)], speed: 5)
        let json = String(decoding: try route.encoded(), as: UTF8.self)
        #expect(json == #"{"interval":1,"mode":"interval","speed":5,"waypoints":[{"latitude":1,"longitude":2},{"latitude":3,"longitude":4}]}"#)
    }

    @Test func ndjsonLogs() throws {
        let text = """
            {"timestamp":"2026-12-03 20:55:44.531234-0800","messageType":"Error","eventMessage":"Boom","processImagePath":"/usr/libexec/thing","processID":42,"subsystem":"com.example","category":""}
            not json
            {"timestamp":"2026-12-03 20:55:45.000000-0800","messageType":"Default","eventMessage":"Hello","processImagePath":"/Applications/App.app/App","processID":7}
            {"timestamp":"2026-12-03 20:55:46.000000-0800","messageType":"Info"}
            """
        let entries = LogParsing.entries(fromNDJSON: Data(text.utf8))
        #expect(entries.count == 2)
        #expect(entries[0].level == .error)
        #expect(entries[0].process == "thing")
        #expect(entries[0].processID == 42)
        #expect(entries[0].subsystem == "com.example")
        #expect(entries[0].category == nil)
        #expect(entries[0].message == "Boom")
        #expect(abs(entries[0].date.timeIntervalSince1970 - 1_796_360_144.531234) < 0.01)
        #expect(entries[1].level == .notice)
        #expect(entries[1].process == "App")
    }

    @Test func logLevels() {
        #expect(LogParsing.level("Debug") == .debug)
        #expect(LogParsing.level("Info") == .info)
        #expect(LogParsing.level("Fault") == .fault)
        #expect(LogParsing.level(nil) == .notice)
    }
}
