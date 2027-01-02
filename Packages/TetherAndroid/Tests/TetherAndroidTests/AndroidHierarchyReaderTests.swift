import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidHierarchyReaderTests {
    private let geometry = AndroidAccessibility.Geometry(
        nativePixelSize: CGSize(width: 1080, height: 2400), scale: 3, orientation: .portrait)
    // The transport records deployment without running the file.
    private let dex = Fixture.url("uiautomator-settings.xml")

    private final class Transport: AdbTransport {
        enum Mode: CaseIterable { case valid, peer, empty, invalidXML, oversized, extraByte, eof, never, oldAgent }
        enum Release { case clean, writeFailure, closeFailure, noEOF, peer, probeFailure, emptyProbe, probeError, cancelled }
        struct Counts {
            var open = 0
            var read = 0
            var touchMaps = 0
            var inFlight = 0
            var overlapped = false
            var close = 0
            var quit = 0
            var dump = 0
            var deployed = 0
        }
        let mode: Mode
        let release: Release
        let counts = Mutex(Counts())
        var totals: Counts { counts.withLock { $0 } }
        let isClosed = false
        func close() {}

        init(_ mode: Mode = .valid, release: Release = .clean) {
            self.mode = mode
            self.release = release
        }

        func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
            var output = ""
            if command.contains("dumpsys accessibility") {
                if totals.quit > 0 {
                    switch release {
                    case .probeFailure: return ShellResult(standardOutput: Data(), standardError: Data(), exitStatus: 2)
                    case .emptyProbe: return ShellResult(standardOutput: Data(), standardError: Data(), exitStatus: 0)
                    case .probeError: return ShellResult(standardOutput: Data("free\n".utf8), standardError: Data("error".utf8), exitStatus: 0)
                    default: break
                    }
                }
                output = mode == .peer || (release == .peer && totals.quit > 0) ? "busy\n" : "free\n"
            } else if command.contains("uiautomator dump") {
                counts.withLock { $0.dump += 1 }
                output = #"<hierarchy><node class="android.widget.TextView" text="Dump"/></hierarchy>"#
            } else {
                #expect(command.contains(AndroidAgentClient.remoteHashPath))
            }
            return ShellResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0)
        }

        func exec(_ command: String, input: Data?, timeout: Duration) async throws -> Data {
            #expect(input?.isEmpty == false)
            counts.withLock { $0.deployed += 1 }
            return Data()
        }

        func open(
            _ service: String, onData: @escaping @Sendable (Data) -> Void,
            onClose: @escaping @Sendable ((any Error)?) -> Void
        ) async throws -> any AdbStreamHandle {
            #expect(service.hasPrefix("exec:CLASSPATH="))
            #expect(service.hasSuffix("dev.tether.agent.HierarchyReader"))
            counts.withLock { $0.open += 1 }
            return Stream(adb: self, receive: onData, finish: onClose)
        }

        private struct Stream: AdbStreamHandle {
            let adb: Transport
            let receive: @Sendable (Data) -> Void
            let finish: @Sendable ((any Error)?) -> Void

            func write(_ data: Data) async throws {
                if data == Data("Q".utf8) {
                    adb.counts.withLock { $0.quit += 1 }
                    switch adb.release {
                    case .writeFailure: throw DeviceError.operationFailed("Could not send Q.")
                    case .closeFailure: finish(DeviceError.operationFailed("Lost the stream."))
                    case .noEOF: break // Only the local close will call finish.
                    case .cancelled:
                        withUnsafeCurrentTask { $0?.cancel() }
                        finish(nil)
                    case .clean, .peer, .probeFailure, .emptyProbe, .probeError: finish(nil)
                    }
                    return
                }
                adb.counts.withLock { state in
                    state.inFlight += 1
                    if state.inFlight > 1 { state.overlapped = true }
                }
                defer { adb.counts.withLock { $0.inFlight -= 1 } }
                if data == Data("T".utf8) {
                    try await touchMap()
                    return
                }
                #expect(data == Data("R".utf8))
                let number = adb.counts.withLock { state in
                    state.read += 1
                    return state.read
                }
                await Task.yield()
                var xml = """
                    <hierarchy rotation="0"><node package="example" class="android.webkit.WebView">\
                    <node class="android.widget.Button" text="Step \(number)" bounds="[0,30][60,90]"/>\
                    </node></hierarchy>
                    """
                switch adb.mode {
                case .oversized: receive(Data([0, 64, 0, 1])); return
                case .eof: receive(Data([0, 0, 0, 10, 60])); finish(nil); return
                case .never: return
                case .empty: xml = "<hierarchy/>"
                case .invalidXML: xml = "<hierarchy><node>"
                case .valid, .extraByte, .peer, .oldAgent: break
                }
                send(Data(xml.utf8))
            }

            /// Answers a touch-map request as the agent does: the JSON of `TouchMap`, numbered.
            private func touchMap() async throws {
                let number = adb.counts.withLock { state in
                    state.touchMaps += 1
                    return state.touchMaps
                }
                await Task.yield()
                switch adb.mode {
                case .oldAgent: finish(nil); return  // An agent without the request ends its loop.
                case .eof: receive(Data([0, 0, 0, 10, 123])); finish(nil); return
                case .oversized: receive(Data([0, 64, 0, 1])); return
                case .never: return
                default: break
                }
                let json = """
                    {"width":1080,"height":2400,"rotation":0,"covers":[],"nodes":[\
                    {"parent":-1,"order":0,"attributes":{"bounds":"[0,0][1080,2400]"}},\
                    {"parent":0,"order":0,"attributes":{"bounds":"[0,0][540,300]","clickable":"true",\
                    "class":"android.widget.Button","text":"Map \(number)"}}]}
                    """
                send(Data(json.utf8))
            }

            private func send(_ payload: Data) {
                var frame = withUnsafeBytes(of: UInt32(payload.count).bigEndian) { Data($0) } + payload
                if adb.mode == .extraByte { frame.append(10) }
                receive(frame.prefix(1))
                receive(frame.subdata(in: 1..<9))
                receive(Data(frame.dropFirst(9)))
            }

            func close() {
                adb.counts.withLock { $0.close += 1 }
                finish(nil)
            }
        }
    }

    @Test func aFastReadAfterInputWaitsForTheAppButBoundsAQuietScreen() {
        let time = ContinuousClock.now
        let response = AndroidTouchResponse(ended: time, frame: 17)
        #expect(response.delay(at: time + .milliseconds(10), frame: 18) == .milliseconds(40))
        #expect(response.delay(at: time + .milliseconds(50), frame: 18) == .zero)
        #expect(response.delay(at: time + .milliseconds(50), frame: 17) == .milliseconds(70))
        #expect(response.delay(at: time + .milliseconds(120), frame: 17) == .zero)
        #expect(response.delay(at: time + .milliseconds(120), frame: nil) == .zero)
        let withoutDisplay = AndroidTouchResponse(ended: time, frame: nil)
        #expect(withoutDisplay.delay(at: time + .milliseconds(50), frame: nil) == .zero)
    }

    @Test func concurrentReadsUseOneStreamButDifferentTrees() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        let labels = try await withThrowingTaskGroup(of: String.self) { group in
            for _ in 0..<8 {
                group.addTask { [geometry] in
                    let tree = try await reader.tree(over: adb, geometry: geometry)
                    let web = try #require(tree.children.first)
                    let button = try #require(web.children.first)
                    #expect(web.role == "WebArea")
                    #expect(button.frame == CGRect(x: 0, y: 10, width: 20, height: 20))
                    return try #require(button.label)
                }
            }
            var values = Set<String>()
            for try await label in group { values.insert(label) }
            return values
        }
        #expect(labels == Set((1...8).map { "Step \($0)" }))
        #expect(adb.totals.open == 1)
        #expect(adb.totals.dump == 0)
        await reader.close()
        #expect(adb.totals.close == 1)
        await #expect(throws: DeviceError.self) { _ = try await reader.tree(over: adb, geometry: geometry) }
    }

    @Test func invalidRepliesFallBackToFreshDump() async throws {
        for mode in Transport.Mode.allCases where ![.valid, .peer, .oldAgent].contains(mode) {
            let adb = Transport(mode)
            let reader = AndroidHierarchyReader(dexURL: dex, timeout: .milliseconds(50))
            let result = try await reader.tree(over: adb, geometry: geometry)
            #expect(result.children.first?.label == "Dump")
            #expect(adb.totals.dump == 1)
            #expect(adb.totals.close >= 1)
            await reader.close()
        }
    }

    @Test func cancellationDoesNotStartAnotherReader() async throws {
        let adb = Transport(.never)
        let reader = AndroidHierarchyReader(dexURL: dex)
        let task = Task { try await reader.tree(over: adb, geometry: geometry) }
        for _ in 0..<100 where adb.totals.read == 0 { try await Task.sleep(for: .milliseconds(5)) }
        #expect(adb.totals.read == 1)
        task.cancel()
        await #expect(throws: CancellationError.self) { _ = try await task.value }
        #expect(adb.totals.dump == 0)
        #expect(adb.totals.close >= 1)
        await reader.close()
    }

    @Test func idleReleasesUiAutomationAndNextReadReconnects() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex, idleTime: .milliseconds(30))
        _ = try await reader.tree(over: adb, geometry: geometry)
        for _ in 0..<100 where adb.totals.close == 0 { try await Task.sleep(for: .milliseconds(5)) }
        #expect(adb.totals.close == 1)
        _ = try await reader.tree(over: adb, geometry: geometry)
        #expect(adb.totals.open == 2)
        #expect(adb.totals.deployed == 1)
        await reader.close()
    }

    @Test func aSeparateDumpReleasesTheWarmReaderAndAllowsReconnection() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        _ = try await reader.tree(over: adb, geometry: geometry)
        #expect(adb.totals.close == 0)
        let dump = try await reader.runUiAutomator("uiautomator dump", over: adb, timeout: .seconds(1))
        #expect(dump.output.contains("Dump"))
        #expect(adb.totals.close == 1)
        #expect(adb.totals.dump == 1)
        _ = try await reader.tree(over: adb, geometry: geometry)
        #expect(adb.totals.open == 2)
        #expect(adb.totals.deployed == 1)
        await reader.close()
    }

    @Test func anotherClientStartsOnlyAfterTheWarmReaderLetGo() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        _ = try await reader.tree(over: adb, geometry: geometry)
        let calls = Mutex(0)
        let closed = try await reader.withUiAutomation(over: adb) {
            calls.withLock { $0 += 1 }
            return adb.totals.close
        }
        #expect(closed == 1)
        #expect(adb.totals.quit == 1)
        #expect(calls.withLock { $0 } == 1)
        let (holds, hasIt) = AsyncStream.makeStream(of: Void.self)
        let (end, letGo) = AsyncStream.makeStream(of: Void.self)
        async let held: Void = reader.withUiAutomation(over: adb) {
            hasIt.finish()
            for await _ in end {}
        }
        for await _ in holds {}
        async let waiting = reader.tree(over: adb, geometry: geometry)
        try await Task.sleep(for: .milliseconds(20)) // real-time: only a reader that does not wait is caught by it
        #expect(adb.totals.open == 1)
        letGo.finish()
        _ = try await (held, waiting)
        #expect(adb.totals.open == 2)
        await reader.close()
    }

    @Test func anUnconfirmedReleaseDoesNotStartTheNextClient() async throws {
        for release in [Transport.Release.writeFailure, .closeFailure, .noEOF, .peer, .probeFailure, .emptyProbe, .probeError] {
            let adb = Transport(release: release)
            let reader = AndroidHierarchyReader(dexURL: dex)
            _ = try await reader.tree(over: adb, geometry: geometry)
            let calls = Mutex(0)
            await #expect(throws: DeviceError.self) {
                try await reader.withUiAutomation(over: adb) { calls.withLock { $0 += 1 } }
            }
            #expect(adb.totals.quit == 1, "\(release)")
            #expect(adb.totals.close == 1, "\(release)")
            #expect(calls.withLock { $0 } == 0, "\(release)")
            await reader.close()
        }
    }

    @Test func cancellationDuringReleaseStopsTheNextClient() async throws {
        let adb = Transport(release: .cancelled)
        let reader = AndroidHierarchyReader(dexURL: dex)
        _ = try await reader.tree(over: adb, geometry: geometry)
        let calls = Mutex(0)
        let task = Task {
            try await reader.withUiAutomation(over: adb) { calls.withLock { $0 += 1 } }
        }
        await #expect(throws: CancellationError.self) { try await task.value }
        #expect(adb.totals.quit == 1)
        #expect(calls.withLock { $0 } == 0)
        await reader.close()
    }

    @Test func existingUiAutomationSessionIsLeftAlone() async {
        let adb = Transport(.peer)
        let reader = AndroidHierarchyReader(dexURL: dex)
        let calls = Mutex(0)
        await #expect(throws: DeviceError.self) {
            try await reader.withUiAutomation(over: adb) { calls.withLock { $0 += 1 } }
        }
        #expect(calls.withLock { $0 } == 0)
        await #expect(throws: DeviceError.self) { _ = try await reader.tree(over: adb, geometry: geometry) }
        await #expect(throws: DeviceError.self) {
            _ = try await reader.runUiAutomator("uiautomator dump", over: adb, timeout: .seconds(1))
        }
        #expect(adb.totals.open == 0)
        #expect(adb.totals.deployed == 0)
        #expect(adb.totals.dump == 0)
    }

    @Test func noDexUsesOriginalDump() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: nil, offReason: "TetherAndroidAgent.dex not found")
        let result = try await reader.tree(over: adb, geometry: geometry)
        #expect(result.children.first?.label == "Dump")
        #expect(adb.totals.open == 0)
        #expect(reader.status == .off("TetherAndroidAgent.dex not found"))
        #expect(reader.status.summary == "uiautomator dump (TetherAndroidAgent.dex not found)")
    }

    @Test func theStatusNamesTheReaderOfTheLastRead() async throws {
        let reader = AndroidHierarchyReader(dexURL: dex, timeout: .milliseconds(50))
        #expect(reader.status == .ready)
        _ = try await reader.tree(over: Transport(), geometry: geometry)
        #expect(reader.status == .agent)
        #expect(reader.status.summary == "On-device reader (TetherAndroidAgent.dex)")
        await reader.close()

        let failing = AndroidHierarchyReader(dexURL: dex, timeout: .milliseconds(50))
        _ = try await failing.tree(over: Transport(.invalidXML), geometry: geometry)
        guard case .fellBack(let reason) = failing.status else {
            Issue.record("expected a fallback, got \(failing.status)")
            return
        }
        #expect(!reason.isEmpty)
        #expect(failing.status.summary.hasPrefix("uiautomator dump (the on-device reader failed: "))
        await failing.close()
    }

    @Test func theFastReaderServesOnlyNewEmulatorsWithTheAgentFile() {
        let file = URL(filePath: "/Users/someone/TetherAndroidAgent.dex")
        func choose(
            emulator: Bool = true, api: Int = 35, foldable: Bool = false, environment: [String: String] = [:],
            file found: URL? = file
        ) -> (dexURL: URL?, offReason: String, missingAgent: Bool) {
            AndroidSession.uiReader(
                isEmulator: emulator, apiLevel: api, isFoldable: foldable, environment: environment, locate: { found })
        }
        #expect(choose().dexURL == file)
        #expect(choose().missingAgent == false)
        let missing = choose(file: nil)
        #expect(missing.dexURL == nil)
        #expect(missing.missingAgent)
        #expect(missing.offReason == "TetherAndroidAgent.dex not found")
        // Only a missing file warns: the other reasons are choices, not a broken install.
        for other in [
            choose(emulator: false, file: nil), choose(api: 32, file: nil), choose(foldable: true, file: nil),
            choose(environment: ["TETHER_ANDROID_UI_READER": "0"], file: nil),
        ] {
            #expect(other.dexURL == nil)
            #expect(!other.missingAgent)
            #expect(!other.offReason.isEmpty)
        }
        #expect(choose(api: 32).offReason == "Android API 32 is older than 33")
    }

    // MARK: Touch maps on the warm reader

    private func decodeMap(_ data: Data) throws -> AndroidTouchMap {
        try AndroidTouchMap(data: data, geometry: geometry)
    }

    private func label(_ map: AndroidTouchMap) -> String? {
        map.hit(at: CGPoint(x: 10, y: 10))?.label
    }

    @Test func theWarmReaderAnswersATouchMapInItsFramedReply() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        let fallbacks = Mutex(0)
        let map = try await reader.touchMap(over: adb, decode: decodeMap) {
            fallbacks.withLock { $0 += 1 }
            throw DeviceError.operationFailed("unexpected fallback")
        }
        // The length and the JSON arrive split across three callbacks.
        #expect(label(map) == "Map 1")
        #expect(fallbacks.withLock { $0 } == 0)
        #expect(adb.totals.touchMaps == 1)
        #expect(adb.totals.open == 1)
        #expect(adb.totals.dump == 0)
        await reader.close()
    }

    @Test func aTouchMapKeepsTheReaderAttachedForTheNextRead() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        _ = try await reader.tree(over: adb, geometry: geometry)
        let map = try await reader.touchMap(over: adb, decode: decodeMap) { throw CancellationError() }
        let tree = try await reader.tree(over: adb, geometry: geometry)
        #expect(label(map) == "Map 1")
        #expect(tree.children.first?.children.first?.label == "Step 2")
        #expect(adb.totals.open == 1)
        #expect(adb.totals.close == 0)
        #expect(adb.totals.deployed == 1)
        await reader.close()
    }

    @Test func aTouchMapOnAColdReaderAttachesItOnce() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        _ = try await reader.touchMap(over: adb, decode: decodeMap) { throw CancellationError() }
        _ = try await reader.tree(over: adb, geometry: geometry)
        _ = try await reader.touchMap(over: adb, decode: decodeMap) { throw CancellationError() }
        #expect(adb.totals.open == 1)
        #expect(adb.totals.touchMaps == 2)
        #expect(adb.totals.read == 1)
        await reader.close()
    }

    @Test func aFailedOrUnknownTouchMapRequestFallsBackWithTheReaderReleased() async throws {
        for mode in [Transport.Mode.oldAgent, .eof, .oversized, .never, .extraByte] {
            let adb = Transport(mode)
            let reader = AndroidHierarchyReader(dexURL: dex, timeout: .milliseconds(50))
            let closedBeforeFallback = Mutex<Int?>(nil)
            let value = try await reader.touchMap(over: adb, decode: { _ in "agent" }) {
                closedBeforeFallback.withLock { $0 = adb.totals.close }
                return "one-shot"
            }
            #expect(value == "one-shot", "\(mode)")
            #expect((closedBeforeFallback.withLock { $0 } ?? 0) >= 1, "\(mode)")
            #expect(adb.totals.touchMaps == 1, "\(mode)")
            // The next read starts a new stream; the old one's bytes cannot reach it.
            if mode == .oldAgent {
                let tree = try await reader.tree(over: adb, geometry: geometry)
                #expect(tree.children.first?.children.first?.label == "Step 1")
                #expect(adb.totals.open == 2)
                #expect(adb.totals.dump == 0)
            }
            await reader.close()
        }
    }

    @Test func aTouchMapTheHostRejectsIsNotUsed() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        let turned = AndroidAccessibility.Geometry(nativePixelSize: geometry.nativePixelSize, scale: 3, orientation: .landscapeLeft)
        let value = try await reader.touchMap(
            over: adb, decode: { try AndroidTouchMap(data: $0, geometry: turned) }, fallback: { nil as AndroidTouchMap? })
        #expect(value == nil)
        #expect(adb.totals.close == 1)
        await reader.close()
    }

    @Test func withoutTheFastReaderOrWithAnotherClientTheOneShotAnswers() async throws {
        for (adb, reader) in [
            (Transport(), AndroidHierarchyReader(dexURL: nil, offReason: "off")),
            (Transport(.peer), AndroidHierarchyReader(dexURL: dex)),
        ] {
            let value = try await reader.touchMap(over: adb, decode: { _ in "agent" }) { "one-shot" }
            #expect(value == "one-shot")
            #expect(adb.totals.open == 0)
            #expect(adb.totals.touchMaps == 0)
            await reader.close()
        }
    }

    @Test func touchMapsAndReadsTakeTurnsOnOneStream() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        let labels = try await withThrowingTaskGroup(of: String.self) { group in
            for index in 0..<16 {
                group.addTask { [geometry] in
                    if index.isMultiple(of: 2) {
                        let tree = try await reader.tree(over: adb, geometry: geometry)
                        return try #require(tree.children.first?.children.first?.label)
                    }
                    let map = try await reader.touchMap(over: adb, decode: { try AndroidTouchMap(data: $0, geometry: geometry) }) {
                        throw DeviceError.operationFailed("unexpected fallback")
                    }
                    return try #require(map.hit(at: CGPoint(x: 10, y: 10))?.label)
                }
            }
            var values = Set<String>()
            for try await label in group { values.insert(label) }
            return values
        }
        #expect(labels == Set((1...8).map { "Step \($0)" } + (1...8).map { "Map \($0)" }))
        #expect(adb.totals.open == 1)
        #expect(adb.totals.close == 0)
        #expect(!adb.totals.overlapped)
        await reader.close()
    }

    @Test func aTouchMapWaitsForAnotherUiAutomationClient() async throws {
        let adb = Transport()
        let reader = AndroidHierarchyReader(dexURL: dex)
        let (holds, hasIt) = AsyncStream.makeStream(of: Void.self)
        let (end, letGo) = AsyncStream.makeStream(of: Void.self)
        async let held: Void = reader.withUiAutomation(over: adb) {
            hasIt.finish()
            for await _ in end {}
        }
        for await _ in holds {}
        async let waiting = reader.touchMap(over: adb, decode: { _ in "agent" }) { "one-shot" }
        try await Task.sleep(for: .milliseconds(20)) // real-time: only a reader that does not wait is caught by it
        #expect(adb.totals.open == 0)
        letGo.finish()
        let (_, value) = try await (held, waiting)
        #expect(value == "agent")
        #expect(adb.totals.open == 1)
        await reader.close()
    }

    @Test func cancellingATouchMapDoesNotStartTheOneShot() async throws {
        let adb = Transport(.never)
        let reader = AndroidHierarchyReader(dexURL: dex)
        let fallbacks = Mutex(0)
        let task = Task {
            try await reader.touchMap(over: adb, decode: { _ in "agent" }) {
                fallbacks.withLock { $0 += 1 }
                return "one-shot"
            }
        }
        for _ in 0..<100 where adb.totals.touchMaps == 0 { try await Task.sleep(for: .milliseconds(5)) }
        task.cancel()
        await #expect(throws: CancellationError.self) { _ = try await task.value }
        #expect(fallbacks.withLock { $0 } == 0)
        #expect(adb.totals.close >= 1)
        await reader.close()
    }
}
