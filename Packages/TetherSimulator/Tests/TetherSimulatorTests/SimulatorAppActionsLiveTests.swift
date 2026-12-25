import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

/// Builds the fixture app and a certificate once for the whole run: compiling is the slow part.
private actor LiveFixtures {
    static let shared = LiveFixtures()

    struct Built {
        var app: URL
        var certificatePEM: URL
    }

    private var built: Built?

    func build() async throws -> Built {
        if let built { return built }
        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-actions-live-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let pem = directory.appending(path: "actions-test.pem")
        let key = directory.appending(path: "actions-test.key")
        let der = directory.appending(path: "actions-test.der")
        let made = try await Subprocess.run(
            URL(filePath: "/usr/bin/openssl"),
            arguments: ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key.path, "-out", pem.path, "-days", "1", "-subj", "/CN=Tether actions test \(UUID().uuidString.prefix(8))"])
        guard made.succeeded else { throw DeviceError.operationFailed("openssl failed: \(made.failureMessage)") }
        let converted = try await Subprocess.run(
            URL(filePath: "/usr/bin/openssl"), arguments: ["x509", "-in", pem.path, "-outform", "der", "-out", der.path])
        guard converted.succeeded else { throw DeviceError.operationFailed("openssl failed: \(converted.failureMessage)") }
        let app = try await AppActionsFixtureApp.build(in: directory, certificate: der)
        let result = Built(app: app, certificatePEM: pem)
        built = result
        return result
    }
}

/// Runs against the booted simulator in `TETHER_SIM_UDID` and leaves it as it found it: status
/// bar not overridden, the fixture app uninstalled, its permissions reset. (The test certificate
/// stays trusted; `simctl` cannot remove a single one.)
@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a booted simulator"))
struct SimulatorAppActionsLiveTests {
    private func openSession() async throws -> SimulatorSession {
        try await LiveSimulator.backend().openSimulatorSession(for: DeviceID(try #require(LiveSimulator.udid)))
    }

    /// Installs the fixture, runs `body`, and removes the fixture and any status bar override.
    private func withFixture(_ body: (SimulatorSession, URL) async throws -> Void) async throws {
        let built = try await LiveFixtures.shared.build()
        let session = try await openSession()
        func restore() async {
            try? await session.setStatusBarOverride(nil)
            try? await session.changePermission(.reset, of: .all, for: nil)
            try? await session.terminateApp(bundleID: AppActionsFixtureApp.bundleID)
            try? await session.uninstallApp(bundleID: AppActionsFixtureApp.bundleID)
        }
        await restore()
        do {
            try await session.installApp(at: built.app)
            try await body(session, built.certificatePEM)
        } catch {
            await restore()
            await session.invalidate()
            throw error
        }
        await restore()
        await session.invalidate()
    }

    /// Launches the fixture fresh and returns what it reported, waiting for the file it writes.
    private func launch(_ session: SimulatorSession, _ label: String, options: AppLaunchOptions = AppLaunchOptions(), arguments: [String] = []) async throws -> AppActionsFixtureApp.State {
        let token = "\(label)-\(UUID().uuidString.prefix(6).lowercased())"
        var options = options
        options.arguments += ["--token", token] + arguments
        options.terminateRunning = true
        try await session.launchApp(bundleID: AppActionsFixtureApp.bundleID, options: options)
        let udid = session.device.id.rawValue
        let container = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"), arguments: ["simctl", "get_app_container", udid, AppActionsFixtureApp.bundleID, "data"])
        let documents = URL(filePath: container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)).appending(path: "Documents")
        let file = documents.appending(path: AppActionsFixtureApp.stateFileName(token: token))
        let deadline = ContinuousClock.now + .seconds(60)
        while ContinuousClock.now < deadline {
            if let data = try? Data(contentsOf: file), let state = try? JSONDecoder().decode(AppActionsFixtureApp.State.self, from: data) { return state }
            try await Task.sleep(for: .milliseconds(300))
        }
        throw DeviceError.timedOut("the fixture app to report \(label); it crashed or hung")
    }

    private func pushTemporaryFiles() -> Set<String> {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: FileManager.default.temporaryDirectory.path)) ?? []
        return Set(names.filter { $0.hasPrefix("tether-push-") })
    }

    @Test func advertisesEveryActionOnAnIPhone() async throws {
        let session = try await openSession()
        #expect(session.appActions == .all)
        await session.invalidate()
    }

    @Test func pushReachesAnInstalledAppAndAMissingAppIsOneClearSentence() async throws {
        try await withFixture { session, _ in
            let before = pushTemporaryFiles()
            try await session.changePermission(.grant, of: .notifications, for: AppActionsFixtureApp.bundleID)
            try await session.sendPushNotification(Data(PushPayload.example.utf8), to: AppActionsFixtureApp.bundleID)
            // Again, with the key Xcode's tools use to name the app.
            let named = #"{"Simulator Target Bundle": "\#(AppActionsFixtureApp.bundleID)", "aps": {"alert": "Named"}}"#
            try await session.sendPushNotification(Data(named.utf8), to: AppActionsFixtureApp.bundleID)

            await #expect(throws: DeviceError.operationFailed("com.example.tether-not-installed is not installed on \(session.device.name), so it cannot receive a notification. Install it first.")) {
                try await session.sendPushNotification(Data(PushPayload.example.utf8), to: "com.example.tether-not-installed")
            }

            // The payload is checked before anything is sent.
            await #expect(throws: PushPayloadProblem.missingAPS) {
                try await session.sendPushNotification(Data(#"{"alert": "no aps"}"#.utf8), to: AppActionsFixtureApp.bundleID)
            }
            await #expect(throws: PushPayloadProblem.self) {
                try await session.sendPushNotification(Data("{".utf8), to: AppActionsFixtureApp.bundleID)
            }
            #expect(pushTemporaryFiles() == before, "a temporary payload file was left behind")
        }
    }

    @Test func aNotificationPermissionCountsAtOnce() async throws {
        try await withFixture { session, _ in
            let app = AppActionsFixtureApp.bundleID
            func decisions() async throws -> [String] {
                let listed = try await session.listPermissions(for: app).entries
                return listed.filter { $0.service == .notifications || $0.service == .notificationsCritical }.map(\.authorization)
            }
            func push() async throws {
                try await session.sendPushNotification(Data(PushPayload.example.utf8), to: app)
            }
            let refused = DeviceError.operationFailed(
                "\(app) is not allowed to show notifications on \(session.device.name). Grant its notifications permission, then send it again.")
            // Nobody has decided anything yet, and an app that asks for nothing has no settings.
            #expect(try await decisions() == [])
            await #expect(throws: refused) { try await push() }

            try await session.changePermission(.grant, of: .notifications, for: app)
            try await push()
            #expect(try await decisions() == ["granted", "denied"])
            try await session.changePermission(.grant, of: .notificationsCritical, for: app)
            try await push()
            #expect(try await decisions() == ["granted", "granted"])
            try await session.changePermission(.revoke, of: .notificationsCritical, for: app)
            try await push()
            #expect(try await decisions() == ["granted", "denied"])

            try await session.changePermission(.revoke, of: .notifications, for: app)
            await #expect(throws: refused) { try await push() }
            #expect(try await decisions() == ["denied", "denied"])
            // Without an app, every app but Apple's own.
            try await session.changePermission(.reset, of: .notifications, for: nil)
            #expect(try await decisions() == [])
            await #expect(throws: refused) { try await push() }

            await #expect(throws: DeviceError.self) {
                try await session.changePermission(.grant, of: .notifications, for: "com.example.tether-not-installed")
            }
        }
    }

    @Test func permissionsCanBeGrantedRevokedAndReset() async throws {
        try await withFixture { session, _ in
            let bundleID = AppActionsFixtureApp.bundleID
            for service in [PrivacyService.location, .photos, .microphone, .contactsLimited, .all] {
                try await session.changePermission(.grant, of: service, for: bundleID)
                try await session.changePermission(.revoke, of: service, for: bundleID)
                try await session.changePermission(.reset, of: service, for: bundleID)
            }
            // Reset needs no app; grant and revoke do, and fail before anything runs.
            try await session.changePermission(.reset, of: .all, for: nil)
            for change in [PermissionChange.grant, .revoke] {
                await #expect(throws: DeviceError.self) {
                    try await session.changePermission(change, of: .location, for: nil)
                }
            }
        }
    }

    @Test func theCleanStatusBarReadsBackEqualAndClearingReadsBackNil() async throws {
        try await withFixture { session, _ in
            #expect(try await session.statusBarOverride() == nil)

            try await session.setStatusBarOverride(.clean)
            #expect(try await session.statusBarOverride() == .clean)

            // What the simulator itself says, with nothing remembered, reads back as clean too.
            let udid = session.device.id.rawValue
            let listed = try await Subprocess.run(URL(filePath: "/usr/bin/xcrun"), arguments: ["simctl", "status_bar", udid, "list"])
            let listing = try #require(StatusBarListing(parsing: listed.standardOutput), Comment(rawValue: listed.standardOutput))
            #expect(listing.override == .clean, Comment(rawValue: listed.standardOutput))

            // Setting a smaller override replaces the clean one.
            let partial = StatusBarOverride(time: "10:30", batteryState: .charging, batteryLevel: 42)
            try await session.setStatusBarOverride(partial)
            #expect(try await session.statusBarOverride() == partial)

            try await session.setStatusBarOverride(nil)
            #expect(try await session.statusBarOverride() == nil)
            try await session.setStatusBarOverride(.clean)
            try await session.setStatusBarOverride(StatusBarOverride())
            #expect(try await session.statusBarOverride() == nil)
        }
    }

    @Test func aTimeSimctlRefusesIsTriedAsADateOrExplainedAndLeavesTheStatusBarCleared() async throws {
        try await withFixture { session, _ in
            // `simctl` refuses the plain 10:00; the same time as today's date is taken.
            try await session.setStatusBarOverride(StatusBarOverride(time: "10:00"))
            #expect(try await session.statusBarOverride()?.time == "10:00")

            try await session.setStatusBarOverride(.clean)
            let refused = "2007-01-09T09:41:00-08:00"
            do {
                try await session.setStatusBarOverride(StatusBarOverride(time: refused))
                Issue.record("A date without fractional seconds was accepted; simctl may have changed, and the note in SimulatorAppActions.statusBarFailure with it")
            } catch let error as DeviceError {
                guard case .operationFailed(let message) = error else { throw error }
                #expect(message.contains("The time \"\(refused)\" was not accepted."), Comment(rawValue: message))
                #expect(!message.contains("domain="), Comment(rawValue: message))
            }
            #expect(try await session.statusBarOverride() == nil)
            // A full ISO date with fractional seconds is taken.
            try await session.setStatusBarOverride(StatusBarOverride(time: "2007-01-09T09:41:00.000-08:00"))
            #expect(try await session.statusBarOverride() != nil)
        }
    }

    /// The question behind the doc comment of `resetKeychain()`: a reset empties the keychain but
    /// keeps the root certificates Tether's network capture trusts.
    @Test func resettingTheKeychainEmptiesItAndKeepsATrustedRootCertificate() async throws {
        try await withFixture { session, certificate in
            let udid = session.device.id.rawValue

            let first = try await launch(session, "keychain-1", arguments: ["--keychain-set", "secret-1"])
            #expect(first.keychainValue == "secret-1", "the fixture could not save a keychain item (status \(first.keychainStatus.map(String.init) ?? "none"))")
            #expect(first.certificateTrusted == false, "the new certificate was trusted before it was added")

            let trust = try await Subprocess.run(URL(filePath: "/usr/bin/xcrun"), arguments: ["simctl", "keychain", udid, "add-root-cert", certificate.path], timeout: .seconds(60))
            #expect(trust.succeeded, Comment(rawValue: trust.failureMessage))
            let trusted = try await launch(session, "keychain-2")
            #expect(trusted.keychainValue == "secret-1")
            #expect(trusted.certificateTrusted == true, Comment(rawValue: trusted.certificateError ?? ""))

            try await session.resetKeychain()
            let after = try await launch(session, "keychain-3")
            #expect(after.keychainValue == nil, "the keychain item survived the reset")
            #expect(after.certificateTrusted == true, "the reset removed the trusted certificate: \(after.certificateError ?? "")")

            // Resetting an empty keychain is fine.
            try await session.resetKeychain()
        }
    }

    /// The question behind `LaunchOverrides`: the launch arguments and `TZ` do what the contract says.
    @Test func launchOverridesChangeTheLanguageLocaleAndTimeZoneOfOneLaunch() async throws {
        try await withFixture { session, _ in
            let plain = try await launch(session, "plain")
            let overrides = LaunchOverrides(language: "fr", locale: "fr_FR", timeZone: "Asia/Tokyo")
            let changed = try await launch(session, "overridden", options: overrides.relaunchOptions)
            #expect(changed.preferredLanguage == "fr")
            #expect(changed.locale == "fr_FR")
            #expect(changed.timeZone == "Asia/Tokyo")

            // Nothing was changed on the device: the next plain launch is as the first.
            let again = try await launch(session, "plain-again")
            #expect(again.preferredLanguage == plain.preferredLanguage)
            #expect(again.locale == plain.locale)
            #expect(again.timeZone == plain.timeZone)
        }
    }

    // MARK: User defaults

    /// What the running fixture's own timer last wrote about its preferences (see `AppActionsFixtureApp`).
    private func liveProbe(_ session: SimulatorSession) async throws -> (standard: String?, group: String?) {
        let container = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"),
            arguments: ["simctl", "get_app_container", session.device.id.rawValue, AppActionsFixtureApp.bundleID, "data"])
        let file = URL(filePath: container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines))
            .appending(path: "Documents").appending(path: AppActionsFixtureApp.liveDefaultsFileName)
        let json = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any]
        return (json?["standardProbe"] as? String, json?["groupProbe"] as? String)
    }

    /// Waits until the running fixture reports `expected`, returning how long that took.
    private func waitForProbe(_ session: SimulatorSession, standard expected: String, timeout: Duration = .seconds(15)) async throws -> Duration? {
        let start = ContinuousClock.now
        while ContinuousClock.now - start < timeout {
            if (try? await liveProbe(session))?.standard == expected { return ContinuousClock.now - start }
            try await Task.sleep(for: .milliseconds(250))
        }
        return nil
    }

    @Test func anAppsOwnPreferencesAndItsAppGroupAreReadWrittenAndDeletedWithTheirTypes() async throws {
        try await withFixture { session, _ in
            let bundleID = AppActionsFixtureApp.bundleID
            let probe = AppActionsFixtureApp.probeKey
            _ = try await launch(session, "defaults", arguments: ["--defaults-set", "std-one", "--group-defaults-set", "grp-one"])

            // Both domains are found, the app's own first.
            let all = try await session.userDefaults(of: bundleID, in: nil)
            #expect(all.map(\.domain) == [DefaultsDomain(name: bundleID, kind: .app), DefaultsDomain(name: AppActionsFixtureApp.appGroup, kind: .appGroup)])
            #expect(all[0].entries.first { $0.key == probe }?.value == .string("std-one"))
            #expect(all[1].entries.first { $0.key == probe }?.value == .string("grp-one"))

            // Every type goes in and comes back as itself.
            let when = Date(timeIntervalSince1970: 1_714_979_289)
            let values: [String: DefaultsValue] = [
                "t.string": .string("héllo \"quoted\" -dash"), "t.int": .integer(-42), "t.real": .real(2), "t.bool": .bool(true),
                "t.date": .date(when), "t.data": .data(Data([0, 1, 254, 255])),
                "t.array": .array([.string("a"), .integer(2), .dictionary(["k": .bool(false)])]),
                "t.dict": .dictionary(["n": .real(1.5), "inner": .array([.integer(1)])]),
            ]
            for (key, value) in values { try await session.setUserDefault(value, forKey: key, in: nil, of: bundleID) }
            let own = try #require(try await session.userDefaults(of: bundleID, in: bundleID).first)
            for (key, value) in values { #expect(own.entries.first { $0.key == key }?.value == value, "\(key)") }
            #expect(own.entries.first { $0.key == probe }?.value == .string("std-one"), "other keys stay")

            // A write replaces the whole value, also when the type changes and for a nested dictionary.
            try await session.setUserDefault(.dictionary(["only": .string("this")]), forKey: "t.dict", in: nil, of: bundleID)
            try await session.setUserDefault(.integer(7), forKey: "t.string", in: nil, of: bundleID)
            let replaced = try #require(try await session.userDefaults(of: bundleID, in: nil).first)
            #expect(replaced.entries.first { $0.key == "t.dict" }?.value == .dictionary(["only": .string("this")]))
            #expect(replaced.entries.first { $0.key == "t.string" }?.value == .integer(7))

            // The group has its own copy of a key.
            try await session.setUserDefault(.string("grp-two"), forKey: probe, in: AppActionsFixtureApp.appGroup, of: bundleID)
            let groupOnly = try await session.userDefaults(of: bundleID, in: AppActionsFixtureApp.appGroup)
            #expect(groupOnly.count == 1)
            #expect(groupOnly[0].entries.first { $0.key == probe }?.value == .string("grp-two"))
            #expect(try await session.userDefaults(of: bundleID, in: bundleID).first?.entries.first { $0.key == probe }?.value == .string("std-one"))

            // Deleting says whether the key was there.
            #expect(try await session.removeUserDefault(forKey: "t.int", in: nil, of: bundleID) == true)
            #expect(try await session.removeUserDefault(forKey: "t.int", in: nil, of: bundleID) == false)
            #expect(try await session.userDefaults(of: bundleID, in: nil).first?.entries.contains { $0.key == "t.int" } == false)

            // A domain the app does not have, an empty key and an app that is not installed are sentences.
            await #expect(throws: UserDefaultsProblem.self) { try await session.userDefaults(of: bundleID, in: "com.apple.springboard") }
            await #expect(throws: UserDefaultsProblem.self) { try await session.setUserDefault(.bool(true), forKey: "", in: nil, of: bundleID) }
            await #expect(throws: DeviceError.self) { try await session.userDefaults(of: "dev.tether.not-installed", in: nil) }
        }
    }

    /// The question behind the relaunch hint: does a running app see an outside write, and does a
    /// new launch see it. Observed on iOS 26.3: the running fixture reads the new value about a
    /// second later in its standard defaults, and a fresh launch reads it at start.
    @Test func aRunningAppSeesAnOutsideWriteAndALaunchedOneReadsIt() async throws {
        try await withFixture { session, _ in
            let bundleID = AppActionsFixtureApp.bundleID
            _ = try await launch(session, "running", arguments: ["--defaults-set", "before"])
            try await session.setUserDefault(.string("after"), forKey: AppActionsFixtureApp.probeKey, in: nil, of: bundleID)
            let waited = try await waitForProbe(session, standard: "after")
            #expect(waited != nil, "the running app never saw the change")

            try await session.setUserDefault(.string("after-relaunch"), forKey: AppActionsFixtureApp.probeKey, in: nil, of: bundleID)
            let relaunched = try await launch(session, "relaunched")
            #expect(relaunched.standardProbe == "after-relaunch")
        }
    }
}
