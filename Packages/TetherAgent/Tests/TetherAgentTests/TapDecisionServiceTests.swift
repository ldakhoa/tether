import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherAgent

struct TapDecisionServiceTests {
    @Test func anOpenSessionHonorsScopeChangesAndRevocation() async throws {
        let bundle = "com.example.Sample"
        let device = FakeBackend.sampleDevices()[0]
        let session = FakeSession(device: device)
        session.setApps([AppInfo(bundleID: bundle, name: "Sample")])
        try await session.launchApp(bundleID: bundle, options: AppLaunchOptions())
        session.setUITree(UIElement(role: "Application", frame: .zero, children: [
            UIElement(role: "Button", label: "Continue", frame: CGRect(x: 40, y: 100, width: 100, height: 40)),
        ]))
        let permission = Mutex<JevScope>(.off)
        let backend = FakeBackend(devices: [device], makeSession: { _ in session })
        let registry = DeviceRegistry(backends: [backend])
        let host = RegistryDeviceHost(registry: registry, jevScope: { permission.withLock { $0 } }, jevAPIKey: { "example" })
        try await host.openSession(deviceId: device.id.rawValue)
        let adapter = try #require(host.session(deviceId: device.id.rawValue) as? SessionAdapter)

        for allowed in [JevScope.off, .app("com.example.Other")] {
            permission.withLock { $0 = allowed }
            let result = await adapter.chooseTap(intent: "Proceed", controls: ["Continue"]) { _, _, _ in
                Issue.record("A disabled or different app must never contact Jev")
                return .unavailable
            }
            guard case .disabled = result else { Issue.record("Expected no permission"); return }
        }
        permission.withLock { $0 = .app(bundle) }
        let enabled = await adapter.chooseTap(intent: "Proceed", controls: ["Continue"]) { _, _, key in
            #expect(key == "example")
            return .choose(index: 0)
        }
        guard case .choose(index: 0) = enabled else { Issue.record("Expected the allowed control"); return }
        permission.withLock { $0 = .allApps }
        let revoked = await adapter.chooseTap(intent: "Proceed", controls: ["Continue"]) { _, _, _ in
            permission.withLock { $0 = .off }
            return .choose(index: 0)
        }
        guard case .disabled = revoked else { Issue.record("An in-flight choice survived revocation"); return }
    }

    @Test func allAppsFollowsTheForegroundButNeverCarriesATapAcrossApps() async throws {
        let first = "com.example.Sample"
        let second = "com.apple.Preferences"
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        session.setApps([AppInfo(bundleID: first, name: "Sample"), AppInfo(bundleID: second, name: "Settings")])
        session.setUITree(UIElement(role: "Button", label: "Continue", frame: .zero))
        let adapter = SessionAdapter(session, jevScope: { .allApps })
        for id in [first, second] {
            try await session.launchApp(bundleID: id, options: AppLaunchOptions())
            let result = await adapter.chooseTap(intent: "Proceed", controls: ["Continue"]) { _, _, _ in
                .choose(index: 0)
            }
            guard case .choose(index: 0) = result else { Issue.record("Expected a choice for \(id)"); return }
        }
        let changed = await adapter.chooseTap(intent: "Proceed", controls: ["Continue"]) { _, _, _ in
            try await session.launchApp(bundleID: first, options: AppLaunchOptions())
            return .choose(index: 0)
        }
        guard case .unavailable = changed else { Issue.record("App changed during inference"); return }
    }

    @Test func allAppsStillRequiresAnIOSSimulatorWithAForegroundApp() async throws {
        for device in FakeBackend.sampleDevices() {
            let session = FakeSession(device: device)
            if device.platform != .iOS || device.kind != .simulator {
                let bundle = "com.example.Sample"
                session.setApps([AppInfo(bundleID: bundle, name: "Sample")])
                try await session.launchApp(bundleID: bundle, options: AppLaunchOptions())
            }
            session.setUITree(UIElement(role: "Button", label: "Continue", frame: .zero))
            let adapter = SessionAdapter(session, jevScope: { .allApps }, jevAPIKey: {
                Issue.record("An unsupported device or missing foreground app read the key")
                return nil
            })
            let result = await adapter.chooseTap(intent: "Proceed", controls: ["Continue"]) { _, _, _ in
                Issue.record("Unexpected Jev request")
                return .ask
            }
            guard case .disabled = result else { Issue.record("Expected no permission"); return }
        }
    }

    @Test func anAppChangeWhileUnlockingKeychainPreventsInference() async throws {
        let bundle = "com.example.Sample"
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        session.setApps([AppInfo(bundleID: bundle, name: "Sample")])
        try await session.launchApp(bundleID: bundle, options: AppLaunchOptions())
        session.setUITree(UIElement(role: "Button", label: "Continue", frame: .zero))
        let adapter = SessionAdapter(session, jevScope: { .allApps }, jevAPIKey: {
            try await session.terminateApp(bundleID: bundle)
            return "example"
        })
        let result = await adapter.chooseTap(intent: "Proceed", controls: ["Continue"]) { _, _, _ in
            Issue.record("An app that left the foreground must never contact Jev")
            return .ask
        }
        guard case .unavailable = result else { Issue.record("Expected Jev to stop"); return }
        let current = try await session.foregroundApp()
        #expect(current == nil)
    }

    private let labels = ["1. Button Cancel", "2. Button Continue"]

    @Test func optionalKeyOnlyGoesInTheAuthorizationHeader() throws {
        let free = try TapDecisionService.makeRequest(intent: "Proceed", labels: labels, apiKey: nil)
        #expect(free.value(forHTTPHeaderField: "Authorization") == nil)
        let request = try TapDecisionService.makeRequest(intent: "Proceed", labels: labels, apiKey: "test-value")
        #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer test-value")
        #expect(request.url == free.url)
        let body = String(decoding: try #require(request.httpBody), as: UTF8.self)
        #expect(!body.contains("test-value"))
        #expect(body.contains("jev-1.13-free"))
        #expect(throws: URLError.self) {
            try TapDecisionService.makeRequest(intent: "Proceed", labels: labels, apiKey: "x\r\ny")
        }
    }

    private func response(
        choice: String = "2. Button Continue", action: String = "tap", confidence: Double = 1,
        canAct: Double = 0.95, cost: Double = 0
    ) throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "model": "jev-1.13-free",
            "usage": ["cost": cost, "opencode": ["billing_source": "free"]] as [String: Any],
            "answers": [
                "target": ["choice": choice, "confidence": confidence] as [String: Any],
                "operation": ["choice": action],
                "can_act": ["noul": canAct],
            ] as [String: Any],
        ])
    }

    @Test func acceptsOnlyListedConfidentAndUnambiguousFreeDecisions() throws {
        let valid = try response()
        guard case .choose(index: 1) = TapDecisionService.parse(valid, status: 200, labels: labels)
        else { Issue.record("Expected the second option"); return }
        for data in try [
            response(choice: "none of these"), response(choice: "unknown"), response(action: "wait"),
            response(action: "ask"), response(action: "plan"), response(canAct: 0.5), response(confidence: 0.5),
            response(cost: 1), Data(),
        ] {
            if case .choose = TapDecisionService.parse(data, status: 200, labels: labels) {
                Issue.record("An unsafe decision selected a target")
            }
        }
        guard case .rateLimited = TapDecisionService.parse(valid, status: 429, labels: labels)
        else { Issue.record("Expected rate limit handoff"); return }
    }
}
