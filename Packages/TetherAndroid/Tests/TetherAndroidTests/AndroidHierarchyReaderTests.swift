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
        enum Mode: CaseIterable { case valid, peer, empty, invalidXML, oversized, extraByte, eof, never }
        struct Counts {
            var open = 0
            var read = 0
            var close = 0
            var dump = 0
            var deployed = 0
        }
        let mode: Mode
        let counts = Mutex(Counts())
        var totals: Counts { counts.withLock { $0 } }
        let isClosed = false
        func close() {}

        init(_ mode: Mode = .valid) { self.mode = mode }

        func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
            var output = ""
            if command.hasPrefix("dumpsys accessibility") {
                if mode == .peer { output = "Ui Automation[eventTypes=TYPES_ALL_MASK]\n" }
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
                if data == Data("Q".utf8) { finish(nil); return }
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
                case .valid, .extraByte, .peer: break
                }
                let payload = Data(xml.utf8)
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
        for mode in Transport.Mode.allCases where mode != .valid && mode != .peer {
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
        let closed = try await reader.withUiAutomation { adb.totals.close }
        #expect(closed == 1)
        async let held: Void = reader.withUiAutomation { try await Task.sleep(for: .milliseconds(80)) }
        try await Task.sleep(for: .milliseconds(20))
        async let waiting = reader.tree(over: adb, geometry: geometry)
        try await Task.sleep(for: .milliseconds(20))
        #expect(adb.totals.open == 1)
        _ = try await (held, waiting)
        #expect(adb.totals.open == 2)
        await reader.close()
    }

    @Test func existingUiAutomationSessionIsLeftAlone() async {
        let adb = Transport(.peer)
        let reader = AndroidHierarchyReader(dexURL: dex)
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
}
