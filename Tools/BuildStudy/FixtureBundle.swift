import Foundation

// SwiftPM copies Fixtures beside the test resources. The Bazel runfiles tree
// already preserves that directory below the module's test sources.
extension Bundle {
    static let module: Bundle = {
        let env = ProcessInfo.processInfo.environment
        let module = String(reflecting: FixtureMarker.self).split(separator: ".")[0]
        let package = module.dropLast("Tests".count)
        let root = URL(filePath: env["TEST_SRCDIR"]!).appending(path: env["TEST_WORKSPACE"]!)
        return Bundle(url: root.appending(path: "Packages/\(package)/Tests/\(module)"))!
    }()
}

private enum FixtureMarker {}
