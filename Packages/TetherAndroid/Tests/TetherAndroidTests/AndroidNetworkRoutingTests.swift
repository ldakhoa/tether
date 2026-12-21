import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

/// A certificate without extensions (X.509 v1, no [0] version field); `openssl x509
/// -subject_hash_old` prints 8f16de46.
private let version1PEM = """
    -----BEGIN CERTIFICATE-----
    MIICODCCAd4CCQDFyjVBF6uK5DAKBggqhkjOPQQDAjAqMRcwFQYDVQQDDA5UZXRo
    ZXIgVGVzdCBDQTEPMA0GA1UECgwGVGV0aGVyMB4XDTI2MTIwNDE0MTIyOFoXDTM2
    MTIwMTE0MTIyOFowKjEXMBUGA1UEAwwOVGV0aGVyIFRlc3QgQ0ExDzANBgNVBAoM
    BlRldGhlcjCCAUswggEDBgcqhkjOPQIBMIH3AgEBMCwGByqGSM49AQECIQD/////
    AAAAAQAAAAAAAAAAAAAAAP///////////////zBbBCD/////AAAAAQAAAAAAAAAA
    AAAAAP///////////////AQgWsY12Ko6k+ez671VdpiGvGUdBrDMU7D2O848PifS
    YEsDFQDEnTYIhucEk2pmeOETnSa3gZ9+kARBBGsX0fLhLEJH+Lzm5WOkQPJ3A32B
    LeszoPShOUXYmMKWT+NC4v4af5uO5+tKfA+eFivOM1drMV7Oy7ZAaDe/UfUCIQD/
    ////AAAAAP//////////vOb6racXnoTzucrC/GMlUQIBAQNCAAS/dySLyMxEfFqx
    NqEhfyr1J74/Xvh5CCCj/ug5SPiXEhGz7kh6tMgQsK8dhuYQWnmetSdzzSZ5wSwl
    UnGEx+Z5MAoGCCqGSM49BAMCA0gAMEUCIAemuYx4y4JMKXCNoGkT8d1r2wls7osD
    14sAj7smxYY5AiEA3L/LtuLmz4+h6PFPCciaR19OtqzkPVwoDYCRCzE/59E=
    -----END CERTIFICATE-----
    """

/// A CA certificate (X.509 v3); `openssl x509 -subject_hash_old` prints 99feaaa7.
private let version3PEM = """
    -----BEGIN CERTIFICATE-----
    MIICVjCCAfygAwIBAgIJAL9OJiurSFEiMAoGCCqGSM49BAMCMCwxGTAXBgNVBAMM
    EFRldGhlciBUZXN0IFJvb3QxDzANBgNVBAoMBlRldGhlcjAeFw0yNjEyMDQxNDEy
    MzRaFw0zNjEyMDExNDEyMzRaMCwxGTAXBgNVBAMMEFRldGhlciBUZXN0IFJvb3Qx
    DzANBgNVBAoMBlRldGhlcjCCAUswggEDBgcqhkjOPQIBMIH3AgEBMCwGByqGSM49
    AQECIQD/////AAAAAQAAAAAAAAAAAAAAAP///////////////zBbBCD/////AAAA
    AQAAAAAAAAAAAAAAAP///////////////AQgWsY12Ko6k+ez671VdpiGvGUdBrDM
    U7D2O848PifSYEsDFQDEnTYIhucEk2pmeOETnSa3gZ9+kARBBGsX0fLhLEJH+Lzm
    5WOkQPJ3A32BLeszoPShOUXYmMKWT+NC4v4af5uO5+tKfA+eFivOM1drMV7Oy7ZA
    aDe/UfUCIQD/////AAAAAP//////////vOb6racXnoTzucrC/GMlUQIBAQNCAARF
    6VIieV/0FzlUpat4QXpgjyvSFtJE6gi++iiPQpCcDlCo3L0mAz+YIfhsGUJSKrCo
    UoP75G8ezKtUPGI1FqCAoxMwETAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMC
    A0gAMEUCIGSKXHpBBpevDv2RUqtnXhBS4xRPhmADtpTZG6Ypni0lAiEAwIbkLkv/
    /bjeWeGH+Zai8yYlKT6I3USycovH0oSR4VM=
    -----END CERTIFICATE-----
    """

/// Records every command and answers from a script: the first rule whose prefix matches.
private final class ScriptedShell: Sendable {
    private let log = Mutex<[String]>([])
    private let rules: Mutex<[(prefix: String, result: ShellResult)]>

    init(_ rules: [(String, String, Int32)] = []) {
        self.rules = Mutex(rules.map { ($0.0, Self.result($0.1, status: $0.2)) })
    }

    var commands: [String] { log.withLock { $0 } }

    var shell: AndroidNetworkRouting.Shell {
        { [self] command in
            log.withLock { $0.append(command) }
            let rule = rules.withLock { rules in rules.first { command.hasPrefix($0.prefix) } }
            return rule?.result ?? Self.result("", status: 0)
        }
    }

    static func result(_ output: String, status: Int32) -> ShellResult {
        ShellResult(
            standardOutput: Data(output.utf8), standardError: Data(status == 0 ? [] : Array("failed".utf8)),
            exitStatus: status)
    }
}

private func route(port: Int = 9300, pem: String = version3PEM) throws -> NetworkRoute {
    let url = FileManager.default.temporaryDirectory.appending(path: "tether-route-test-\(UUID().uuidString).pem")
    try pem.write(to: url, atomically: true, encoding: .utf8)
    return NetworkRoute(proxyHost: AndroidNetworkRouting.hostAlias, proxyPort: port, certificateURL: url)
}

struct AndroidNetworkRoutingTests {
    // MARK: Certificate name

    @Test func namesTheCertificateAsAndroidsSystemStoreDoes() throws {
        #expect(try AndroidNetworkRouting.systemStoreName(pem: version1PEM) == "8f16de46.0")
        #expect(try AndroidNetworkRouting.systemStoreName(pem: version3PEM) == "99feaaa7.0")
        #expect(throws: DeviceError.self) { try AndroidNetworkRouting.systemStoreName(pem: "not a certificate") }
    }

    // MARK: Route on

    @Test func withSuTheCertificateGoesIntoTheSystemStoreThenTheProxyIsSet() async throws {
        let shell = ScriptedShell([
            (AndroidNetworkRouting.rootAccessCommand, "su\n", 0),
            ("su 0 sh -c", "trusted\n", 0),
        ])
        let routing = AndroidNetworkRouting(shell: shell.shell, apiLevel: 29)
        let step = try await routing.apply(try route())
        #expect(step == nil)
        let commands = shell.commands
        #expect(commands.count == 4)
        #expect(commands[0].hasPrefix("printf '%s\\n' '-----BEGIN CERTIFICATE-----"))
        #expect(commands[0].hasSuffix("> /data/local/tmp/tether-ca.pem && chmod 644 /data/local/tmp/tether-ca.pem"))
        #expect(commands[1] == AndroidNetworkRouting.rootAccessCommand)
        #expect(commands[2].hasPrefix("su 0 sh -c '"))
        // The store is overlaid with a tmpfs, never remounted writable: nothing reaches the image.
        #expect(commands[2].contains("f=$d/99feaaa7.0"))
        #expect(commands[2].contains("mount -t tmpfs tmpfs $d"))
        #expect(commands[2].contains("umount $d"))
        #expect(!commands[2].contains("remount"))
        #expect(commands[2].contains("chcon u:object_r:system_file:s0"))
        #expect(
            commands[3]
                == "echo '10.0.2.2:9300' > /data/local/tmp/tether-network-route && settings put global http_proxy '10.0.2.2:9300'"
        )
    }

    @Test func asRootTheScriptRunsWithoutSu() async throws {
        let shell = ScriptedShell([
            (AndroidNetworkRouting.rootAccessCommand, "root\n", 0),
            ("sh -c", "trusted\n", 0),
        ])
        let step = try await AndroidNetworkRouting(shell: shell.shell, apiLevel: 33).apply(try route())
        #expect(step == nil)
        #expect(shell.commands[2].hasPrefix("sh -c '"))
    }

    @Test func withoutRootThePersonInstallsTheCertificateFromDownloads() async throws {
        let shell = ScriptedShell([(AndroidNetworkRouting.rootAccessCommand, "none\n", 0)])
        let step = try await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).apply(try route())
        #expect(step == AndroidNetworkRouting.personStep(apiLevel: 29))
        let commands = shell.commands
        #expect(commands.count == 4)
        #expect(commands[2] == "mkdir -p /sdcard/Download && cp /data/local/tmp/tether-ca.pem /sdcard/Download/Tether-CA.crt")
        #expect(commands[3].hasSuffix("settings put global http_proxy '10.0.2.2:9300'"))
        #expect(!commands.contains { $0.contains("su 0 sh") || $0.contains("mount") })
    }

    @Test func aFailedSystemStoreStepFallsBackToThePerson() async throws {
        let shell = ScriptedShell([
            (AndroidNetworkRouting.rootAccessCommand, "su\n", 0),
            ("su 0 sh -c", "", 1),
        ])
        let step = try await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).apply(try route())
        #expect(step != nil)
        #expect(shell.commands[3].hasSuffix("/sdcard/Download/Tether-CA.crt"))
        #expect(shell.commands[4] == AndroidNetworkRouting.setProxyCommand("10.0.2.2:9300"))
    }

    @Test func fromAndroid14ThePersonInstallsTheCertificate() async throws {
        let shell = ScriptedShell([(AndroidNetworkRouting.rootAccessCommand, "su\n", 0)])
        let step = try await AndroidNetworkRouting(shell: shell.shell, apiLevel: 34).apply(try route())
        #expect(step == AndroidNetworkRouting.personStep(apiLevel: 34))
        #expect(!shell.commands.contains(AndroidNetworkRouting.rootAccessCommand))
    }

    @Test func thePersonsStepIsOneSentenceForEachSettingsLayout() {
        for level in [29, 34] {
            let step = AndroidNetworkRouting.personStep(apiLevel: level)
            #expect(step.hasPrefix("On the emulator, open Settings › Security › Encryption & credentials"))
            #expect(step.contains("Tether-CA.crt"))
            #expect(step.contains("only apps that trust user certificates"))
            #expect(!step.dropLast().contains(". ") && step.hasSuffix("."))
        }
        #expect(AndroidNetworkRouting.personStep(apiLevel: 29).contains("Install from storage"))
        #expect(AndroidNetworkRouting.personStep(apiLevel: 30).contains("Install a certificate › CA certificate"))
    }

    @Test func aBadRouteRunsNothing() async throws {
        let shell = ScriptedShell()
        let routing = AndroidNetworkRouting(shell: shell.shell, apiLevel: 29)
        var bad = try route()
        bad.proxyHost = "10.0.2.2; reboot"
        await #expect(throws: DeviceError.self) { try await routing.apply(bad) }
        bad = try route(port: 0)
        await #expect(throws: DeviceError.self) { try await routing.apply(bad) }
        #expect(shell.commands.isEmpty)
    }

    @Test func aProxyThatCannotBeSetFailsTheRoute() async throws {
        let shell = ScriptedShell([
            (AndroidNetworkRouting.rootAccessCommand, "none\n", 0),
            (AndroidNetworkRouting.setProxyCommand("10.0.2.2:9300"), "", 255),
        ])
        await #expect(throws: DeviceError.operationFailed("Failed to set the emulator's proxy: failed")) {
            try await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).apply(try route())
        }
    }

    // MARK: Route off

    /// Run the actual cleanup command against a temporary marker and a stand-in for Android's
    /// settings tool. A failed read or an acknowledged but ineffective reset must be retryable.
    @Test(arguments: [
        ("return 1", false, false),
        ("echo 10.0.2.2:9300", true, false),
        ("echo 10.0.2.2:8888", false, true),
        ("if [ -e changed ]; then echo null; else echo 10.0.2.2:9300; fi", true, true),
    ])
    func cleanupKeepsTheMarkerUntilTheProxyIsKnownToBeOff(read: String, changes: Bool, succeeds: Bool) throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: folder) }
        let marker = folder.appending(path: "marker")
        try "10.0.2.2:9300".write(to: marker, atomically: true, encoding: .utf8)
        let clear = AndroidNetworkRouting.clearProxyCommand.replacingOccurrences(
            of: AndroidNetworkRouting.markerPath, with: "marker")
        let process = Process()
        process.currentDirectoryURL = folder
        process.executableURL = URL(filePath: "/bin/sh")
        process.arguments = ["-c", """
            settings() {
                if [ "$1" = get ]; then \(read); else touch changed; fi
            }
            \(clear)
            """]
        try process.run()
        process.waitUntilExit()
        #expect((process.terminationStatus == 0) == succeeds)
        #expect(FileManager.default.fileExists(atPath: marker.path) == !succeeds)
        #expect(FileManager.default.fileExists(atPath: folder.appending(path: "changed").path) == changes)
    }

    @Test func offClearsOnlyTetherSettingAtOnce() async throws {
        let shell = ScriptedShell()
        try await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).remove()
        #expect(shell.commands == [AndroidNetworkRouting.clearProxyCommand])
        let command = AndroidNetworkRouting.clearProxyCommand
        #expect(command.contains("[ \"$current\" = \"$m\" ]"))
        #expect(command.contains("settings put global http_proxy :0 && settings delete global http_proxy"))
        #expect(command.hasSuffix("rm -f /data/local/tmp/tether-network-route"))
    }

    @Test func offThatFailsThrows() async throws {
        let shell = ScriptedShell([(AndroidNetworkRouting.clearProxyCommand, "", 1)])
        await #expect(throws: DeviceError.self) {
            try await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).remove()
        }
    }

    // MARK: A route left behind

    @Test func aRouteLeftBehindIsTakenOffWhenItsProxyIsGone() async throws {
        let shell = ScriptedShell([(AndroidNetworkRouting.readRouteCommand, "10.0.2.2:9300|10.0.2.2:9300\n", 0)])
        let checked = Mutex<[Int]>([])
        await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).clearIfStale { port in
            checked.withLock { $0.append(port) }
            return false
        }
        #expect(checked.withLock { $0 } == [9300])
        #expect(shell.commands == [AndroidNetworkRouting.readRouteCommand, AndroidNetworkRouting.clearProxyCommand])
    }

    @Test func aRouteWhoseProxyListensStays() async throws {
        let shell = ScriptedShell([(AndroidNetworkRouting.readRouteCommand, "10.0.2.2:9300|10.0.2.2:9300\n", 0)])
        await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).clearIfStale { _ in true }
        #expect(shell.commands == [AndroidNetworkRouting.readRouteCommand])
    }

    @Test func withoutAMarkerNothingIsTouched() async throws {
        let shell = ScriptedShell()
        await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).clearIfStale { _ in false }
        #expect(shell.commands == [AndroidNetworkRouting.readRouteCommand])
    }

    @Test func aSettingAPersonChangedOnlyLosesTheMarker() async throws {
        // The clear command compares the setting with the marker, so the person's proxy stays.
        let shell = ScriptedShell([(AndroidNetworkRouting.readRouteCommand, "10.0.2.2:9300|10.0.2.2:8888\n", 0)])
        await AndroidNetworkRouting(shell: shell.shell, apiLevel: 29).clearIfStale { _ in true }
        #expect(shell.commands == [AndroidNetworkRouting.readRouteCommand, AndroidNetworkRouting.clearProxyCommand])
    }
}
