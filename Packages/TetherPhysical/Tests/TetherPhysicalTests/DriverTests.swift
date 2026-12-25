import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import Testing

@testable import TetherPhysical

@Suite("Driver protocol")
struct DriverProtocolTests {
    @Test func readyLine() throws {
        let line = #"2026-12-03 10:00:00.000 xctest[42:7] TETHER-DRIVER-READY {"version":"# + "\(DriverWire.version)" + #","port":8123,"addresses":["192.0.2.4","fe80::1%en0"]}"#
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
            from: ["192.0.0.2", "192.0.2.4", "fe80::abcd%en2", "::1", "fe80::1%lo0", "2001:db8::5", "192.0.2.4"],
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

@Suite("Touch fallback")
struct DriverInputTests {
    // Both fingers in a gesture use the same time origin, even if building a track takes time.
    private let start = ContinuousClock.now

    private func track(_ points: [(Double, Double, Double)]) -> DriverInput.Track {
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

@Suite("Recorded touches")
struct RecordedTouchTests {
    private func track(_ points: [(Double, Double, Double)], from start: ContinuousClock.Instant) -> DriverInput.Track {
        var track = DriverInput.Track()
        for (x, y, seconds) in points {
            track.points.append(CGPoint(x: x, y: y))
            track.times.append(start + .milliseconds(Int64(seconds * 1000)))
        }
        track.ended = true
        return track
    }

    private func times(_ finger: DriverWire.Finger) -> [Double] {
        finger.samples.map { ($0.t * 1000).rounded() / 1000 }
    }

    @Test func pathAndTimingAreKept() throws {
        let start = ContinuousClock.now
        let curve = track([(100, 600, 0), (110, 500, 0.05), (140, 400, 0.1), (190, 320, 0.15), (250, 280, 0.2)], from: start)
        let touch = try #require(DriverInput.touch(for: [0: curve]))
        #expect(touch.fingers.count == 1)
        #expect(touch.fingers[0].samples.map { DriverWire.Point(x: $0.x, y: $0.y) } == curve.points.map(DriverInput.wire))
        #expect(times(touch.fingers[0]) == [0, 0.05, 0.1, 0.15, 0.2])
        #expect(touch.problem == nil)
    }

    @Test func fastSamplesAreThinnedKeepingTheEnds() throws {
        let start = ContinuousClock.now
        // A trackpad's 120 moves a second for one second.
        let points = (0...120).map { step in (100.0, 800.0 - Double(step) * 5, Double(step) / 120) }
        let touch = try #require(DriverInput.touch(for: [0: track(points, from: start)]))
        let samples = touch.fingers[0].samples
        #expect(samples.count <= 62)
        #expect(samples.count >= 55)
        #expect(samples.first == DriverWire.Sample(x: 100, y: 800, t: 0))
        #expect(samples.last?.y == 200)
        #expect(abs((samples.last?.t ?? 0) - 1) < 0.001)
        let slots = samples.dropLast().map { Int(($0.t * DriverInput.samplesPerSecond).rounded(.down)) }
        #expect(Set(slots).count == slots.count)
    }

    @Test func aTouchDownAndLiftTogetherStillTakeTime() throws {
        let start = ContinuousClock.now
        let touch = try #require(DriverInput.touch(for: [0: track([(10, 20, 0), (10, 20, 0)], from: start)]))
        #expect(times(touch.fingers[0]) == [0, DriverInput.shortestTouch])
        // Moves that arrived in the same batch keep their order with time between them.
        let batched = DriverInput.thinned([
            DriverWire.Sample(x: 0, y: 0, t: 0), DriverWire.Sample(x: 0, y: 50, t: 0.2), DriverWire.Sample(x: 0, y: 90, t: 0.2),
        ])
        #expect(batched.count == 3)
        #expect(batched[2].t > batched[1].t)
    }

    @Test func fingersShareOneClock() throws {
        let start = ContinuousClock.now
        let first = track([(100, 400, 0), (60, 400, 0.4)], from: start)
        let second = track([(200, 400, 0.1), (240, 400, 0.4)], from: start)
        let touch = try #require(DriverInput.touch(for: [1: second, 0: first]))
        #expect(touch.fingers.count == 2)
        #expect(touch.fingers[0].samples.first?.x == 100)
        #expect(times(touch.fingers[0]) == [0, 0.4])
        #expect(times(touch.fingers[1]) == [0.1, 0.4])
        #expect(abs(touch.duration - 0.4) < 0.001)
    }

    @Test func cancelledOrEmptyTouchesPlayNothing() {
        var cancelled = track([(1, 1, 0)], from: .now)
        cancelled.cancelled = true
        #expect(DriverInput.touch(for: [0: cancelled]) == nil)
        #expect(DriverInput.touch(for: [:]) == nil)
    }

    @Test func gesturesMadeHere() throws {
        let tap = DriverInput.tap(at: CGPoint(x: 5, y: 6))
        #expect(tap.fingers[0].samples == [DriverWire.Sample(x: 5, y: 6, t: 0), DriverWire.Sample(x: 5, y: 6, t: DriverInput.shortestTouch)])

        let press = DriverInput.press(at: CGPoint(x: 5, y: 6), seconds: 1.5)
        #expect(press.duration == 1.5)

        let swipe = DriverInput.swipe(from: CGPoint(x: 200, y: 700), to: CGPoint(x: 200, y: 300), seconds: 0.3)
        let samples = swipe.fingers[0].samples
        #expect(samples.count == 19)
        #expect(samples.first == DriverWire.Sample(x: 200, y: 700, t: 0))
        #expect(samples.last == DriverWire.Sample(x: 200, y: 300, t: 0.3))
        #expect(zip(samples, samples.dropFirst()).allSatisfy { $0.t < $1.t && $0.y > $1.y })

        let held = DriverInput.swipe(from: CGPoint(x: 0, y: 800), to: CGPoint(x: 0, y: 400), seconds: 0.5, holdSeconds: 0.8)
        #expect(held.fingers[0].samples.suffix(2).map(\.y) == [400, 400])
        #expect(abs(held.duration - 1.3) < 0.001)

        let pinch = DriverInput.pinch(at: CGPoint(x: 200, y: 400), scale: 2, seconds: 0.5)
        #expect(pinch.fingers.count == 2)
        let a = try #require(pinch.fingers[0].samples.last)
        let b = try #require(pinch.fingers[1].samples.last)
        #expect(b.x - a.x == 200)
        #expect(pinch.fingers[0].samples.first?.x == 150)
        #expect(pinch.problem == nil)
    }

    @Test func wireShape() throws {
        let touch = DriverWire.Touch(fingers: [DriverWire.Finger(samples: [DriverWire.Sample(x: 1, y: 2, t: 0), DriverWire.Sample(x: 1, y: 2, t: 0.05)])])
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        #expect(String(decoding: try encoder.encode(touch), as: UTF8.self) == #"{"fingers":[{"samples":[{"t":0,"x":1,"y":2},{"t":0.05,"x":1,"y":2}]}]}"#)
        #expect(try JSONDecoder().decode(DriverWire.Touch.self, from: encoder.encode(touch)) == touch)
    }

    @Test func aFlickRestsOnItsTouchDownFirst() {
        let flick = DriverInput.swipe(from: CGPoint(x: 200, y: 600), to: CGPoint(x: 200, y: 450), seconds: 0.08)
        let settled = DriverInput.settled(flick)
        let before = flick.fingers[0].samples.map(\.t)
        let after = settled.fingers[0].samples.map(\.t)
        #expect(after[0] == 0)
        #expect(abs(after[1] - DriverInput.settleTime) < 1e-9)
        // Everything after the touch down moves by the same amount, so the speed is kept.
        let delay = after[1] - before[1]
        #expect(zip(before.dropFirst(), after.dropFirst()).allSatisfy { abs($1 - $0 - delay) < 1e-9 })
        #expect(settled.fingers[0].samples.map(\.y) == flick.fingers[0].samples.map(\.y))

        // Both fingers of a pinch wait together; a touch that already rests is left alone.
        let pinch = DriverInput.settled(DriverInput.pinch(at: CGPoint(x: 200, y: 400), scale: 2, seconds: 0.5))
        #expect(pinch.fingers.allSatisfy { abs($0.samples[1].t - DriverInput.settleTime) < 1e-9 })
        let press = DriverInput.press(at: CGPoint(x: 10, y: 10), seconds: 1)
        #expect(DriverInput.settled(press) == press)
        #expect(DriverInput.settled(DriverInput.tap(at: CGPoint(x: 10, y: 10))) == DriverInput.tap(at: CGPoint(x: 10, y: 10)))
    }

    @Test func badTouchesAreRefused() {
        func touch(_ samples: [(Double, Double, Double)]...) -> DriverWire.Touch {
            DriverWire.Touch(fingers: samples.map { DriverWire.Finger(samples: $0.map { DriverWire.Sample(x: $0.0, y: $0.1, t: $0.2) }) })
        }
        #expect(DriverWire.Touch(fingers: []).problem != nil)
        #expect(touch([]).problem != nil)
        #expect(touch([(0, 0, 0.5), (0, 0, 0.2)]).problem != nil)
        #expect(touch([(0, .nan, 0)]).problem != nil)
        #expect(touch([(0, 0, 0), (0, 0, 500)]).problem != nil)
        #expect(touch([(0, 0, 0), (0, 0, 0.1)], [(5, 5, 0.05), (5, 5, 0.1)]).problem == nil)
    }

    @Test func fallbackKeepsRestsAtBothEnds() throws {
        let touch = DriverInput.swipe(from: CGPoint(x: 0, y: 800), to: CGPoint(x: 0, y: 400), seconds: 0.5, holdSeconds: 0.8)
        guard case .drag(let drag) = DriverInput.gesture(for: touch) else {
            Issue.record("Expected a drag")
            return
        }
        #expect(drag.points == [DriverWire.Point(x: 0, y: 800), DriverWire.Point(x: 0, y: 400)])
        #expect(drag.pressSeconds < 0.05)
        #expect(abs(drag.holdSeconds - 0.8) < 0.05)
        #expect(abs(drag.velocity - 800) < 100)
    }
}

@Suite("Gesture spacing")
struct GestureSpacingTests {
    @Test func aGestureSentToAnIdleDeviceDoesNotWait() {
        #expect(DriverInput.pauseBeforePlaying(gap: nil, sinceAnswer: nil) == 0)
        #expect(DriverInput.pauseBeforePlaying(gap: 1, sinceAnswer: nil) == 0)
        #expect(DriverInput.pauseBeforePlaying(gap: 1, sinceAnswer: 2) == 0)
    }

    @Test func aDoubleTapIsNotSlowed() {
        #expect(DriverInput.pauseBeforePlaying(gap: 0.1, sinceAnswer: 0) == 0)
        #expect(DriverInput.pauseBeforePlaying(gap: 0.2, sinceAnswer: 0) == 0)
    }

    @Test func tapsMadeApartStayApartWhenTheSecondWaited() {
        // The earlier gesture answered just now, about 0.22 s after it lifted on the device.
        let pause = DriverInput.pauseBeforePlaying(gap: 1, sinceAnswer: 0)
        #expect(abs(pause - 0.18) < 0.001)
        #expect(pause + DriverInput.answerDelay > 0.36)
        // Part of the pause has passed already.
        #expect(abs(DriverInput.pauseBeforePlaying(gap: 1, sinceAnswer: 0.1) - 0.08) < 0.001)
    }
}

@Suite("Gesture order")
struct GestureQueueTests {
    final class Log: Sendable {
        let entries = Mutex<[String]>([])
        func add(_ entry: String) { entries.withLock { $0.append(entry) } }
    }

    @Test func gesturesPlayOneAfterAnotherInOrder() async throws {
        let queue = GestureQueue()
        let log = Log()
        let playing = Mutex(0)
        var tasks: [Task<Void, any Error>] = []
        for index in 0..<6 {
            tasks.append(queue.enqueue {
                let overlapping = playing.withLock { $0 += 1; return $0 }
                log.add("start \(index)\(overlapping > 1 ? " overlapping" : "")")
                // Earlier gestures take longer, so a queue that ran them at once would finish them out of order.
                try await Task.sleep(for: .milliseconds(30 - index * 5))
                playing.withLock { $0 -= 1 }
                log.add("end \(index)")
            })
        }
        for task in tasks { try await task.value }
        #expect(log.entries.withLock { $0 } == (0..<6).flatMap { ["start \($0)", "end \($0)"] })
    }

    @Test func aFailedGestureDoesNotStopTheNext() async throws {
        struct Failed: Error {}
        let queue = GestureQueue()
        let log = Log()
        let first = queue.enqueue {
            try await Task.sleep(for: .milliseconds(20))
            throw Failed()
        }
        let second = queue.enqueue { log.add("second") }
        await #expect(throws: Failed.self) { try await first.value }
        try await second.value
        #expect(log.entries.withLock { $0 } == ["second"])
    }
}

@Suite("Driver builds")
struct DriverBuildTests {
    @Test func aBuildFromOtherSourcesIsNotUsed() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "tether-driver-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: root) }
        let project = root.appending(path: "Driver/TetherDriver.xcodeproj", directoryHint: .isDirectory)
        let runner = root.appending(path: "Driver/TetherDriverUITests", directoryHint: .isDirectory)
        let wire = root.appending(path: "Sources/TetherPhysical/Driver/DriverWire.swift")
        for folder in [project, runner, wire.deletingLastPathComponent()] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }
        try Data("project".utf8).write(to: project.appending(path: "project.pbxproj"))
        try Data("runner".utf8).write(to: runner.appending(path: "DriverTests.swift"))
        try Data("wire".utf8).write(to: wire)

        let derivedData = root.appending(path: "DerivedData", directoryHint: .isDirectory)
        let products = derivedData.appending(path: "Build/Products", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: products, withIntermediateDirectories: true)
        try Data().write(to: products.appending(path: "TetherDriver_TetherDriver_iphonesimulator27.2-arm64.xctestrun"))

        let manager = DriverManager(
            destination: DriverDestination(udid: "00000000-0000-0000-0000-00000000A001", isSimulator: true),
            configuration: DriverConfiguration(projectURL: project, derivedDataURL: derivedData)
        )
        // A build with no stamp (an older Tether's) is not used.
        #expect(await manager.builtTestRun() != nil)
        #expect(await manager.currentTestRun() == nil)

        let stamp = derivedData.appending(path: "TetherDriver-iphonesimulator.stamp")
        try Data(DriverManager.sourceStamp(projectURL: project).utf8).write(to: stamp)
        #expect(await manager.currentTestRun() != nil)
        #expect(DriverManager.sourceStamp(projectURL: project).hasPrefix("wire \(DriverWire.version), 3 files"))

        // A changed runner source makes the build stale.
        try Data("runner, changed".utf8).write(to: runner.appending(path: "DriverTests.swift"))
        #expect(await manager.currentTestRun() == nil)
    }

    @Test func theDerivedDataFolderCanBeChosen() {
        let chosen = DriverConfiguration.fromEnvironment([DriverConfiguration.derivedDataVariable: "/Users/someone/Driver"])
        #expect(chosen.derivedDataURL.path(percentEncoded: false).hasPrefix("/Users/someone/Driver"))
        #expect(DriverConfiguration.fromEnvironment([:]).derivedDataURL == DriverConfiguration.defaultDerivedDataURL)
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
