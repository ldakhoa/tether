import Foundation

/// Debug test timing only. Keep all identifiers, tokens and device data out of the trace.
struct FleetLocalProofTimer {
    enum Stage: String { case received, registry, renewed }

    #if DEBUG
    private static let enabled = ProcessInfo.processInfo.environment["TETHER_TEST_PROOF_TIMING"] == "1"
    private let start = Self.enabled ? DispatchTime.now().uptimeNanoseconds : nil
    #endif

    init() {
        mark(.received)
    }

    func mark(_ stage: Stage) {
        #if DEBUG
        guard let start else { return }
        let elapsed = (DispatchTime.now().uptimeNanoseconds - start) / 1_000
        let line = "Fleet callback \(stage.rawValue) \(elapsed)\n"
        try? FileHandle.standardError.write(contentsOf: Data(line.utf8))
        #endif
    }
}
