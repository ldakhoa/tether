import Foundation
import TetherCore

/// A watch simulator paired with an iPhone simulator, as `simctl list pairs` reports it.
struct SimulatorPair: Equatable, Sendable {
    var watch: DeviceID
    var phone: DeviceID
    var phoneName: String
}

/// Reads which watch simulators are paired with which iPhone simulators, for the Info tab.
enum SimulatorPairs {
    /// Reads the pairs from `simctl list pairs --json`. Empty when simctl cannot say.
    @Sendable static func live() async -> [SimulatorPair] {
        let outcome = await ProcessRunning.run(ProcessRequest(
            executable: URL(filePath: "/usr/bin/xcrun"), arguments: ["simctl", "list", "pairs", "--json"],
            timeout: .seconds(15)))
        guard outcome.succeeded else { return [] }
        return parse(Data(outcome.standardOutput.utf8))
    }

    /// The pairs in `simctl list pairs --json` output, sorted by watch.
    static func parse(_ json: Data) -> [SimulatorPair] {
        struct Listing: Decodable {
            struct Pair: Decodable {
                struct Device: Decodable {
                    var name: String
                    var udid: String
                }

                var watch: Device
                var phone: Device
            }

            var pairs: [String: Pair]
        }
        guard let listing = try? JSONDecoder().decode(Listing.self, from: json) else { return [] }
        return listing.pairs.values
            .map { SimulatorPair(watch: DeviceID($0.watch.udid), phone: DeviceID($0.phone.udid), phoneName: $0.phone.name) }
            .sorted { $0.watch.rawValue < $1.watch.rawValue }
    }
}
