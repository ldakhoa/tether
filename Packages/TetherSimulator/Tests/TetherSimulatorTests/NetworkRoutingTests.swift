import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

struct NetworkRouteEnvironmentTests {
    private let ours = "/Users/me/Library/Application Support/dev.tether.Tether/NetworkRouting/abc123/libTetherNetworkRoute.dylib"

    @Test func insertingIntoNothingIsJustOurs() {
        #expect(NetworkRouteEnvironment.inserting(ours, into: nil) == ours)
        #expect(NetworkRouteEnvironment.inserting(ours, into: "") == ours)
    }

    @Test func insertingKeepsWhatIsThereAndAppendsOurs() {
        #expect(NetworkRouteEnvironment.inserting(ours, into: "/lib/a.dylib:/lib/b.dylib") == "/lib/a.dylib:/lib/b.dylib:\(ours)")
    }

    @Test func insertingTwiceDoesNotRepeatOurs() {
        let once = NetworkRouteEnvironment.inserting(ours, into: "/lib/a.dylib")
        #expect(NetworkRouteEnvironment.inserting(ours, into: once) == once)
    }

    @Test func insertingReplacesAnOlderBuildOfOurs() {
        let older = "/x/NetworkRouting/old/libTetherNetworkRoute.dylib"
        #expect(NetworkRouteEnvironment.inserting(ours, into: "\(older):/lib/a.dylib") == "/lib/a.dylib:\(ours)")
    }

    @Test func removingOnlyOursLeavesNothingToSet() {
        #expect(NetworkRouteEnvironment.removingOurs(from: ours) == nil)
        #expect(NetworkRouteEnvironment.removingOurs(from: nil) == nil)
        #expect(NetworkRouteEnvironment.removingOurs(from: "") == nil)
    }

    @Test func removingStripsOursAndKeepsTheRestInOrder() {
        #expect(NetworkRouteEnvironment.removingOurs(from: "/lib/a.dylib:\(ours):/lib/b.dylib") == "/lib/a.dylib:/lib/b.dylib")
        #expect(NetworkRouteEnvironment.removingOurs(from: "/lib/a.dylib") == "/lib/a.dylib")
    }

    @Test func aLibraryWithAnotherNameIsNeverOurs() {
        #expect(!NetworkRouteEnvironment.isOurs("/lib/libTetherNetworkRoute.dylib.bak"))
        #expect(!NetworkRouteEnvironment.isOurs("/lib/libOther.dylib"))
        #expect(NetworkRouteEnvironment.isOurs(ours))
    }

    @Test func stoppingAfterStartingRestoresTheOriginal() {
        let original = "/lib/a.dylib:/lib/b.dylib"
        let started = NetworkRouteEnvironment.inserting(ours, into: original)
        #expect(NetworkRouteEnvironment.removingOurs(from: started) == original)
    }
}

struct NetworkRouteLibraryTests {
    @Test func versionNameFollowsTheSource() {
        #expect(NetworkRouteLibrary.versionName(source: "a") == NetworkRouteLibrary.versionName(source: "a"))
        #expect(NetworkRouteLibrary.versionName(source: "a") != NetworkRouteLibrary.versionName(source: "b"))
    }

    @Test func defaultDirectoryIsInApplicationSupportNotCaches() {
        let path = NetworkRouteLibrary.defaultDirectory.path
        #expect(path.hasSuffix("Library/Application Support/dev.tether.Tether/NetworkRouting"))
        #expect(!path.contains("Caches"))
    }

    @Test func helperCacheDependsOnSourceAndBuildArguments() {
        let directory = URL(filePath: "/NetworkRouting")
        let helper = NetworkRouteHelper.binaryURL(in: directory, source: "first")
        #expect(helper == NetworkRouteHelper.binaryURL(in: directory, source: "first"))
        #expect(helper != NetworkRouteHelper.binaryURL(in: directory, source: "second"))
        #expect(NetworkRouteHelper.versionName(source: "first") != NetworkRouteLibrary.versionName(source: "first"))
    }

    @Test func buildsAUniversalSignedLibraryAndReusesIt() async throws {
        try await checkBuild(NetworkRouteLibrary.self, fileName: "libTetherNetworkRoute.dylib")
    }

    @Test func buildsAUniversalSignedHelperAndReusesIt() async throws {
        try await checkBuild(NetworkRouteHelper.self, fileName: "TetherNetworkProxy")
    }

    private func checkBuild<Binary: NetworkRouteBinary>(_ binary: Binary.Type, fileName: String) async throws {
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }

        let built = try await binary.ensureBuilt(in: directory)
        #expect(built == binary.binaryURL(in: directory))
        #expect(built.lastPathComponent == fileName)
        #expect(built.path.hasPrefix(directory.path))
        #expect(FileManager.default.isExecutableFile(atPath: built.path))

        let archs = try await Subprocess.run(URL(filePath: "/usr/bin/xcrun"), arguments: ["lipo", "-archs", built.path])
        #expect(archs.succeeded, "\(archs.failureMessage)")
        #expect(Set(archs.standardOutput.split(separator: " ").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }) == ["arm64", "x86_64"])

        let verify = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--verify", built.path])
        #expect(verify.succeeded, "\(verify.failureMessage)")

        let modified = try FileManager.default.attributesOfItem(atPath: built.path)[.modificationDate] as? Date
        let again = try await binary.ensureBuilt(in: directory)
        #expect(again == built)
        #expect(try FileManager.default.attributesOfItem(atPath: built.path)[.modificationDate] as? Date == modified)

        let left = try FileManager.default.contentsOfDirectory(atPath: built.deletingLastPathComponent().path)
        #expect(left == [fileName])
    }

    @Test func aBrokenSourceFailsWithTheCompilerMessageAndLeavesNothingBehind() async throws {
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = "this is not C"
        await #expect(throws: DeviceError.self) {
            _ = try await NetworkRouteLibrary.ensureBuilt(in: directory, source: source)
        }
        #expect(!FileManager.default.fileExists(atPath: NetworkRouteLibrary.binaryURL(in: directory, source: source).path))
    }
}

final class SimulatorNetworkRoutingTests: Sendable {
    private let udid = "00000000-0000-0000-0000-00000000A001"
    private let directory = temporaryDirectory()
    private let commands = Mutex<[[String]]>([])
    private var certificate: URL { directory.appending(path: "root.pem") }
    private var helper: URL { NetworkRouteHelper.binaryURL(in: directory) }
    private var library: URL { NetworkRouteLibrary.binaryURL(in: directory) }
    private var route: NetworkRoute { NetworkRoute(proxyHost: " 127.0.0.1 ", proxyPort: 9091, certificateURL: certificate) }
    private var trust: [String] { ["keychain", udid, "add-root-cert", certificate.path] }
    private var setProxy: [String] { ["spawn", udid, helper.path, "set", "127.0.0.1", "9091"] }
    private var clearProxy: [String] { ["spawn", udid, helper.path, "clear"] }
    private var getLibraries: [String] { ["spawn", udid, "launchctl", "getenv", "DYLD_INSERT_LIBRARIES"] }

    deinit { try? FileManager.default.removeItem(at: directory) }

    private func stubBinary(_ url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("stub".utf8).write(to: url)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
    }

    private var listDevices: [String] { ["list", "-j", "devices"] }

    /// `simctl list -j devices` with the test simulator in `state`, or without it when nil.
    private func listing(_ state: String?) -> String {
        let device = state.map { #"{"udid":"\#(udid)","state":"\#($0)","name":"Test iPhone"}"# }
        return #"{"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-27-0":[\#(device ?? "")]}}"#
    }

    private func routing(
        helperStatus: Int32 = 0, trustStatus: Int32 = 0, inserted: String = "", listed: String? = nil
    ) throws -> SimulatorNetworkRouting {
        try Data().write(to: certificate)
        try stubBinary(helper)
        let simctl = Simctl(developerDirectory: URL(filePath: "/Developer")) { [self] _, arguments, _, _ in
            #expect(arguments.first == "simctl")
            let command = Array(arguments.dropFirst())
            commands.withLock { $0.append(command) }
            if command == listDevices {
                return ProcessOutput(status: 0, standardOutput: listed ?? listing("Booted"), standardError: "")
            }
            if command == getLibraries {
                return ProcessOutput(status: inserted.isEmpty ? 1 : 0, standardOutput: inserted, standardError: "")
            }
            let status = command == trust ? trustStatus : command.contains(helper.path) ? helperStatus : 0
            return ProcessOutput(status: status, standardOutput: "", standardError: status == 0 ? "" : "unavailable")
        }
        return SimulatorNetworkRouting(simctl: simctl, udid: udid, name: "Test iPhone", directory: directory)
    }

    @Test func trustsFirstAndUsesOnlyTheSimulatorProxy() async throws {
        try await routing().setNetworkRoute(route)
        #expect(commands.withLock { $0 } == [trust, setProxy])
        #expect(!FileManager.default.fileExists(atPath: library.path))
    }

    @Test func trustFailureDoesNotAttemptEitherRoute() async throws {
        let routing = try routing(trustStatus: 1)
        await #expect(throws: DeviceError.self) { try await routing.setNetworkRoute(route) }
        #expect(commands.withLock { $0 } == [trust])
    }

    @Test func helperFailureFallsBackToInjection() async throws {
        try stubBinary(library)
        try await routing(helperStatus: 1, inserted: "/lib/other.dylib").setNetworkRoute(route)
        #expect(commands.withLock { $0 } == [trust, setProxy, getLibraries, [
            "spawn", udid, "launchctl", "setenv", "DYLD_INSERT_LIBRARIES", "/lib/other.dylib:\(library.path)",
            "TETHER_PROXY_HOST", "127.0.0.1", "TETHER_PROXY_PORT", "9091",
        ]])
    }

    @Test(arguments: ["", "/lib/other.dylib"])
    func clearWithoutOurLibraryNeverWritesLaunchd(inserted: String) async throws {
        try await routing(inserted: inserted).setNetworkRoute(nil)
        #expect(commands.withLock { $0 } == [clearProxy, getLibraries])
    }

    @Test func clearPreservesOtherLibraries() async throws {
        try await routing(inserted: "\(library.path):/lib/other.dylib").setNetworkRoute(nil)
        #expect(commands.withLock { $0 } == [clearProxy, getLibraries,
            ["spawn", udid, "launchctl", "setenv", "DYLD_INSERT_LIBRARIES", "/lib/other.dylib"],
            ["spawn", udid, "launchctl", "unsetenv", "TETHER_PROXY_HOST", "TETHER_PROXY_PORT"],
        ])
    }

    @Test func clearRemovesFallbackEvenWhenHelperIsUnavailable() async throws {
        try await routing(helperStatus: 1, inserted: library.path).setNetworkRoute(nil)
        #expect(commands.withLock { $0 } == [clearProxy, getLibraries,
            ["spawn", udid, "launchctl", "unsetenv", "TETHER_PROXY_HOST", "TETHER_PROXY_PORT", "DYLD_INSERT_LIBRARIES"],
        ])
    }

    @Test func clearReportsFailureWhenThereIsNoFallback() async throws {
        let routing = try routing(helperStatus: 1)
        await #expect(throws: DeviceError.self) { try await routing.setNetworkRoute(nil) }
        #expect(commands.withLock { $0 } == [clearProxy, getLibraries, listDevices])
    }

    /// A simulator that is off has no route left to clear: its launchd environment and dynamic
    /// store start empty at the next boot. So a reset that fails because it is off succeeds,
    /// and the device it was cleaned up for is free again.
    @Test(arguments: [true, false])
    func clearSucceedsOnASimulatorThatIsOffOrGone(listed: Bool) async throws {
        let routing = try routing(helperStatus: 1, listed: listing(listed ? "Shutdown" : nil))
        try await routing.setNetworkRoute(nil)
        #expect(commands.withLock { $0 } == [clearProxy, getLibraries, listDevices])
    }

    @Test(arguments: ["Booted", "Shutting Down"])
    func clearStillFailsOnASimulatorThatIsNotOff(state: String) async throws {
        let routing = try routing(helperStatus: 1, listed: listing(state))
        await #expect(throws: DeviceError.self) { try await routing.setNetworkRoute(nil) }
    }

    @Test func clearStillFailsWhenTheSimulatorsCannotBeListed() async throws {
        let routing = try routing(helperStatus: 1, listed: "not JSON")
        await #expect(throws: DeviceError.self) { try await routing.setNetworkRoute(nil) }
    }
}
