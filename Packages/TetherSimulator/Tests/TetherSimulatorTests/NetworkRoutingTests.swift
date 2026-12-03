import Foundation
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

    /// Compiles with the real iOS Simulator SDK (about a second); needs Xcode installed.
    @Test func buildsAUniversalSignedLibraryAndReusesIt() async throws {
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }

        let library = try await NetworkRouteLibrary.ensureBuilt(in: directory)
        #expect(library == NetworkRouteLibrary.libraryURL(in: directory))
        #expect(library.lastPathComponent == "libTetherNetworkRoute.dylib")
        #expect(library.path.hasPrefix(directory.path))

        let archs = try await Subprocess.run(URL(filePath: "/usr/bin/xcrun"), arguments: ["lipo", "-archs", library.path])
        #expect(archs.succeeded, "\(archs.failureMessage)")
        #expect(Set(archs.standardOutput.split(separator: " ").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }) == ["arm64", "x86_64"])

        let verify = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--verify", library.path])
        #expect(verify.succeeded, "\(verify.failureMessage)")

        let built = try FileManager.default.attributesOfItem(atPath: library.path)[.modificationDate] as? Date
        let again = try await NetworkRouteLibrary.ensureBuilt(in: directory)
        #expect(again == library)
        #expect(try FileManager.default.attributesOfItem(atPath: library.path)[.modificationDate] as? Date == built)

        // Nothing but the library is left in its folder: the scratch folder is gone.
        let left = try FileManager.default.contentsOfDirectory(atPath: library.deletingLastPathComponent().path)
        #expect(left == ["libTetherNetworkRoute.dylib"])
    }

    @Test func aBrokenSourceFailsWithTheCompilerMessageAndLeavesNothingBehind() async throws {
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = "this is not C"
        await #expect(throws: DeviceError.self) {
            _ = try await NetworkRouteLibrary.ensureBuilt(in: directory, source: source)
        }
        #expect(!FileManager.default.fileExists(atPath: NetworkRouteLibrary.libraryURL(in: directory, source: source).path))
    }
}
