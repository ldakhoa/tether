import Foundation
import Testing
import TetherCore
@testable import TetherSimulator

struct NetworkRouteFolderTests {
    private let support = URL(filePath: "/Users/a/Library/Application Support", directoryHint: .isDirectory)

    @Test func eachBuildHasItsOwnFolder() {
        #expect(NetworkRouteLibrary.directory(for: .release, support: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/dev.tether.Tether/NetworkRouting/")
        #expect(NetworkRouteLibrary.directory(for: .resolving("dev.tether.Tether.debug"), support: support).path(percentEncoded: false)
            == "/Users/a/Library/Application Support/dev.tether.Tether.debug/NetworkRouting/")
    }
}
