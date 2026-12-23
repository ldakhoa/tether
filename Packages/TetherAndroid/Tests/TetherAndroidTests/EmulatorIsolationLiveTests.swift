import Foundation
import Network
import Testing
import TetherCore

@testable import TetherAndroid

/// Two disposable emulators beside each other, as two Fleet workers of one Mac run them. Run with
/// `Scripts/with-emulator.sh --no-boot TetherTest-Fleet-CI-<UUID>` and `ANDROID_AVD_HOME` set to a
/// new folder, which gets both devices. `TETHER_LIVE_APK` names a built Lakeside, `TETHER_LIVE_IMAGE`
/// the system image (`system-images/android-35/google_apis/arm64-v8a/`).
@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_EMULATOR_ISOLATION_LIVE_TESTS"] == "1"))
struct EmulatorIsolationLiveTests {
    @Test func anAppReachesNeitherItsNeighbourNorThisMac() async throws {
        let environment = ProcessInfo.processInfo.environment
        let apk = URL(filePath: try #require(environment["TETHER_LIVE_APK"]))
        let home = URL(filePath: try #require(environment["ANDROID_AVD_HOME"]), directoryHint: .isDirectory)
        try #require(environment["TETHER_ISOLATED_TEST_DEVICES"] == "1")
        let installed = try AndroidSDK.locate().get()
        let sdk = AndroidSDK(root: installed.root, avdHome: home)
        let backend = AndroidBackend(sdk: sdk)
        let image = try #require(environment["TETHER_LIVE_IMAGE"])
        let emulators = try (0..<2).map { _ in
            try DedicatedEmulator(sdk: sdk, device: backend.createWorker(
                name: "TetherTest-Fleet-CI-" + UUID().uuidString, templateID: "phone", runtimeID: image))
        }
        do {
            for emulator in emulators { try await emulator.waitForBoot() }
            try await check(emulators[0], neighbour: emulators[1], apk: apk)
        } catch {
            for emulator in emulators { try? await emulator.stop() }
            throw error
        }
        for emulator in emulators { try await emulator.stop() }
    }

    private func check(_ emulator: DedicatedEmulator, neighbour: DedicatedEmulator, apk: URL) async throws {
        let session = try await emulator.openSession()
        defer { Task { await session.invalidate() } }

        // Straight after the first boot, when a keyboard event is most likely to be lost.
        try await session.installApp(at: apk)
        _ = try await session.launchApp(bundleID: "com.example.lakeside", options: AppLaunchOptions())
        let field = try await element(session) { $0.label == "Email" }
        try await session.tap(at: field.center)
        try await session.typeText("someone@example.com")
        _ = try await element(session) { $0.value == "someone@example.com" || $0.label == "someone@example.com" }
        #expect(try await session.screenshot().image.width > 0)

        // Metro's port shows that the guest has a network by now, unless somebody has it here.
        if let metro = Listener(port: 8081) {
            let deadline = ContinuousClock.now + .seconds(60)
            var reached = false
            while !reached, ContinuousClock.now < deadline {
                reached = try await answers(session, "10.0.2.2", metro.port)
            }
            #expect(reached)
            metro.stop()
        }
        let standIn = try #require(Listener(port: 0))
        defer { standIn.stop() }
        let row = neighbour.owner.ports
        for host in ["10.0.2.2", "fec0::2"] {
            for port in [Int(standIn.port), row.console, row.console + 1, row.grpc] {
                #expect(try await !answers(session, host, UInt16(port)), "\(host) \(port)")
            }
        }
        for host in ["127.0.0.1", "::1"] { #expect(try await !answers(session, host, 5555), "\(host)") }
        // Android's own apps crash when they miss something of the Mac, with a dialog that takes
        // the keys of the app under test for a moment.
        let crashes = try await session.adb.shell("logcat -d -b events | grep am_crash", timeout: .seconds(10))
        #expect(crashes.output.isEmpty)
    }

    private func element(
        _ session: AndroidSession, where matches: @Sendable (UIElement) -> Bool
    ) async throws -> UIElement {
        let deadline = ContinuousClock.now + .seconds(20)
        while ContinuousClock.now < deadline {
            if let found = try await session.uiTree().first(where: matches) { return found }
            try await Task.sleep(for: .milliseconds(200))
        }
        throw DeviceError.timedOut("the element")
    }

    /// Whether a connection from inside the guest is taken.
    private func answers(_ session: AndroidSession, _ host: String, _ port: UInt16) async throws -> Bool {
        try await session.adb.shell("nc -w 2 \(host) \(port) </dev/null", timeout: .seconds(10)).succeeded
    }
}

/// Takes connections on this Mac's loopback, IPv4 and IPv6, and closes them.
private final class Listener: Sendable {
    let port: UInt16
    private let listener: NWListener

    init?(port: UInt16) {
        guard let listener = try? NWListener(using: .tcp, on: NWEndpoint.Port(rawValue: port) ?? .any) else { return nil }
        let ready = DispatchSemaphore(value: 0)
        listener.stateUpdateHandler = { state in
            switch state {
            case .ready, .failed, .cancelled: ready.signal()
            default: break
            }
        }
        listener.newConnectionHandler = { connection in
            connection.start(queue: .global())
            DispatchQueue.global().asyncAfter(deadline: .now() + 1) { connection.cancel() }
        }
        listener.start(queue: .global())
        ready.wait()
        guard listener.state == .ready, let port = listener.port else { return nil }
        self.listener = listener
        self.port = port.rawValue
    }

    func stop() { listener.cancel() }
}
