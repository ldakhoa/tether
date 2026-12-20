import Foundation
import Testing

/// Use the separately built CLI when available. Record errors without
/// interrupting retirement of the test daemon or simulator.
func checkWorkerDoctor(state: URL, slot: URL? = nil, occupied: Bool, generation: String? = nil) {
    guard let cli = ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_CLI"] else { return }
    do {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: cli)
        var arguments = ["doctor", "worker", "--state-dir", state.path, "--json"]
        if let slot { arguments += ["--pool-slot", slot.path] }
        process.arguments = arguments
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        guard process.waitForExit() else {
            Issue.record("The doctor command closed its output and is still running")
            return
        }
        #expect(process.terminationReason == .exit)
        #expect(process.terminationStatus == (occupied ? 1 : 0))
        #expect(!String(decoding: data, as: UTF8.self).contains(state.path))
        struct Report: Decodable {
            struct Check: Decodable {
                let id: String
                let status: String
                let worker_generation: String?
            }
            let common: [Check]
        }
        let report = try JSONDecoder().decode(Report.self, from: data)
        let id = slot == nil ? "simulator_cleanup" : "pool_slot_cleanup"
        let check = report.common.first { $0.id == id }
        #expect(check?.status == (occupied ? "fail" : "ok"))
        #expect(check?.worker_generation == generation)
    } catch {
        Issue.record(error)
    }
}
