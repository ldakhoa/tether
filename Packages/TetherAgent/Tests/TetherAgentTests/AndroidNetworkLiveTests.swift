import Foundation
import Testing
import TetherAgent
import TetherAndroid
import TetherCore

/// Network capture on a real Android emulator, at service level (no app): the route, the
/// certificate, HTTP and HTTPS through the proxy, the route taken off on stop, and a route left
/// behind taken off by the next session. Runs only with `TETHER_ANDROID_NETWORK_LIVE_TESTS=1`,
/// inside `Scripts/with-emulator.sh`, which boots the test AVD and stops it whatever happens:
///
///     Scripts/heavy.sh swift build -j 8 --build-tests --package-path Packages/TetherAgent
///     TETHER_ANDROID_NETWORK_LIVE_TESTS=1 TETHER_NETWORK_LIVE_DATA_DIR=<scratch folder> \
///         Scripts/with-emulator.sh TetherTest-Net \
///         Scripts/heavy.sh swift test -j 8 --package-path Packages/TetherAgent --filter AndroidNetworkLiveTests
///
/// The AVD must exist (`tether-android create TetherTest-Net phone <google_apis image>`); a
/// `google_apis` image lets Tether trust its certificate itself. The emulator loads example.com
/// in Chrome, which must be on the image. Each step prints a line.
@Suite(
    .enabled(
        if: ProcessInfo.processInfo.environment["TETHER_ANDROID_NETWORK_LIVE_TESTS"] == "1"
            && ProcessInfo.processInfo.environment["TETHER_EMULATOR_AVD"] != nil,
        "set TETHER_ANDROID_NETWORK_LIVE_TESTS=1 and run inside Scripts/with-emulator.sh"))
struct AndroidNetworkLiveTests {
    let environment = ProcessInfo.processInfo.environment
    static let chrome = "com.android.chrome"

    @Test func captureOnAnEmulator() async throws {
        let id = DeviceID(try #require(environment["TETHER_EMULATOR_AVD"]))
        let backend = AndroidBackend()
        let dataDirectory = environment["TETHER_NETWORK_LIVE_DATA_DIR"].map { URL(filePath: $0, directoryHint: .isDirectory) }
            ?? FileManager.default.temporaryDirectory.appending(path: "tether-android-net-\(UUID().uuidString)")
        let service = try ProxyNetworkCaptureService(dataDirectory: dataDirectory)

        // Booted, and Android finished starting.
        let deadline = ContinuousClock.now + .seconds(240)
        while try await backend.devices().first(where: { $0.id == id })?.state != .booted {
            guard ContinuousClock.now < deadline else { Issue.record("The emulator did not boot."); return }
            try await Task.sleep(for: .seconds(2))
        }
        var session = try await backend.openAndroidSession(for: id)
        let api = try await shell(session, "getprop ro.build.version.sdk; getprop ro.build.type; getprop ro.product.cpu.abi")
        step("emulator", api.replacingOccurrences(of: "\n", with: " "))
        #expect(try await shell(session, "settings get global http_proxy") == "null")

        // Chrome runs before capture starts, so it shows whether apps already running follow the route.
        let hasChrome = try await shell(session, "pm list packages \(Self.chrome)").contains(Self.chrome)
        try #require(hasChrome, "Chrome is not on this image")
        _ = try await session.runShell(
            "echo '_ --disable-fre --no-default-browser-check --no-first-run' > /data/local/tmp/chrome-command-line; "
                + "chmod 644 /data/local/tmp/chrome-command-line; am set-debug-app --persistent \(Self.chrome)")
        try await open(session, "about:blank")
        try await Task.sleep(for: .seconds(8))
        step("chrome", "running before capture: \(try await shell(session, "pidof \(Self.chrome)"))")

        // Start: the proxy setting points at the Mac's loopback through the host alias.
        let status = try await service.startCapture(on: session)
        let port = try #require(status.proxyPort)
        #expect(status.routing == .automatic)
        #expect(status.proxyHost == "10.0.2.2")
        step("start", "proxy \(status.proxyHost ?? "?"):\(port); certificate step: \(status.certificateStep ?? "none")")
        #expect(try await shell(session, "settings get global http_proxy") == "10.0.2.2:\(port)")
        let certificate = try await service.rootCertificateURL()
        let name = try await shell(
            session, "ls /system/etc/security/cacerts/ | wc -l; grep ' /system/etc/security/cacerts ' /proc/mounts")
        step("certificate", "system store: \(name.replacingOccurrences(of: "\n", with: " | ")); Mac file \(certificate.lastPathComponent)")
        let trustedItself = status.certificateStep == nil

        // An http:// and an https:// page in the running Chrome.
        let stamp = UUID().uuidString.prefix(8).lowercased()
        let httpURL = "http://example.com/?tether=\(stamp)-http"
        let httpsURL = "https://example.com/?tether=\(stamp)-https"
        try await open(session, httpURL)
        _ = try await waitFor(.seconds(60)) {
            await service.requests(for: id).first { $0.url == httpURL && $0.status != nil }
        }
        try await open(session, httpsURL)
        let recorded = try await waitFor(.seconds(60)) {
            let requests = await service.requests(for: id)
            let plain = requests.first { $0.url == httpURL && $0.status != nil }
            let secure = requests.first { $0.url == httpsURL && $0.status != nil }
            return trustedItself ? plain.flatMap { p in secure.map { (p, $0) } } : plain.map { ($0, $0) }
        }
        let all = await service.requests(for: id)
        for request in all.filter({ $0.host.hasSuffix("example.com") }) {
            step("recorded", "#\(request.id) \(request.kind.rawValue) \(request.method) \(request.url) → \(request.status.map(String.init) ?? "\(request.state)")")
        }
        step("recorded", "\(all.count) requests in all; certificate trust: \(await service.status(for: id).certificateTrust.rawValue)")
        let (plain, secure) = try #require(recorded, "example.com was not recorded over both schemes")
        #expect(plain.kind == .http && plain.status == 200)
        if trustedItself {
            #expect(secure.kind == .http && secure.status == 200)
            let body = try await service.body(.response, of: secure.id)
            let page = String(decoding: body?.data ?? Data(), as: UTF8.self)
            #expect(page.contains("Example Domain"))
            #expect(await service.status(for: id).certificateTrust == .trusted)
        }

        // Stop: the setting is gone, the marker too; the certificate stays until a restart.
        try await service.stopCapture(deviceID: id)
        let after = try await shell(session, "settings get global http_proxy; ls /data/local/tmp/tether-network-route 2>&1")
        step("stop", after.replacingOccurrences(of: "\n", with: " | "))
        #expect(after.hasPrefix("null\n"))
        #expect(after.contains("No such file"))

        // A route left behind (the app quit while capturing) whose proxy is gone: the next session
        // takes it off when it opens.
        try await session.setNetworkRoute(NetworkRoute(proxyHost: "10.0.2.2", proxyPort: 1, certificateURL: certificate))
        #expect(try await shell(session, "settings get global http_proxy") == "10.0.2.2:1")
        await session.invalidate()
        session = try await backend.openAndroidSession(for: id)
        let cleared = try await shell(session, "settings get global http_proxy")
        step("left behind", "after the next session opened: \(cleared)")
        #expect(cleared == "null")

        _ = try? await session.runShell("am force-stop \(Self.chrome); rm -f /data/local/tmp/chrome-command-line; am clear-debug-app")
        await service.stopAllCaptures()
        await session.invalidate()
    }

    private func shell(_ session: AndroidSession, _ command: String) async throws -> String {
        try await session.runShell(command).output.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func open(_ session: AndroidSession, _ url: String) async throws {
        let result = try await session.runShell(
            "am start -a android.intent.action.VIEW -d \(AndroidParsing.shellQuoted(url)) \(Self.chrome)")
        #expect(result.status == 0, "\(result.error)")
    }

    private func waitFor<T>(_ limit: Duration, _ check: () async throws -> T?) async throws -> T? {
        let deadline = ContinuousClock.now + limit
        while ContinuousClock.now < deadline {
            if let value = try await check() { return value }
            try await Task.sleep(for: .seconds(1))
        }
        return nil
    }

    private func step(_ name: String, _ detail: String) {
        print("[android-network] \(name): \(detail)")
    }
}
