import Foundation
import Testing
import TetherAgent
import TetherCore

/// The folders the agent server and the app's services keep, for the release and a Debug build.
struct IdentityFolderTests {
    private let support = URL(filePath: "/Users/a/Library/Application Support", directoryHint: .isDirectory)

    @Test func theReleaseFoldersAreFixed() {
        #expect(ProxyNetworkCaptureService.dataDirectory(for: .release, support: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/dev.tether.Tether/Network/")
        #expect(LiveBuildHistoryService.defaultStoreURL(for: .release, support: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/dev.tether.Tether/BuildHistory/builds.jsonl")
    }

    @Test func aDebugBuildKeepsItsOwn() {
        let debug = TetherIdentity.resolving("dev.tether.Tether.debug")
        #expect(ProxyNetworkCaptureService.dataDirectory(for: debug, support: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/dev.tether.Tether.debug/Network/")
        #expect(LiveBuildHistoryService.defaultStoreURL(for: debug, support: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/dev.tether.Tether.debug/BuildHistory/builds.jsonl")
    }
}
