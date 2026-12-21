import Foundation
import Testing

/// Match the package tests' --no-parallel setting. Bazel limits concurrent
/// binaries, but each binary also needs to serialize its Swift Testing suites.
@main
enum SerialTestMain {
    static func main() async {
        let environment = ProcessInfo.processInfo.environment
        var arguments = Testing.__CommandLineArguments_v0()
        arguments.parallel = false
        arguments.xunitOutput = environment["XML_OUTPUT_FILE"]
        if let filter = environment["TESTBRIDGE_TEST_ONLY"], !filter.isEmpty {
            arguments.filter = [filter]
        }
        let status: CInt = await Testing.__swiftPMEntryPoint(passing: arguments)
        exit(status)
    }
}
