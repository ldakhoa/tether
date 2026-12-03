import Foundation
import Network

/// Launch arguments for automation (UI tests, the live check). None are needed for normal use.
///
///   -TetherHost <host:port>      connect to this address instead of the Mac found over Bonjour
///   -TetherPairCode <code>       pair with that Mac (or the only one found) using this code
///   -TetherDevice <name or id>   open this device once connected
///   -TetherResetPairings         forget every paired Mac and this device's key first
///   -TetherShowStats             show frame rate and latency over the mirror
struct LaunchOptions: Sendable {
    var host: NWEndpoint?
    var pairCode: String?
    var device: String?
    var resetPairings = false
    var showStats = false

    static let current = LaunchOptions(arguments: ProcessInfo.processInfo.arguments)

    init(arguments: [String]) {
        func value(_ flag: String) -> String? {
            guard let index = arguments.firstIndex(of: flag), arguments.indices.contains(index + 1) else { return nil }
            return arguments[index + 1]
        }
        if let host = value("-TetherHost"), let colon = host.lastIndex(of: ":"),
           let port = UInt16(host[host.index(after: colon)...]).flatMap(NWEndpoint.Port.init(rawValue:)) {
            self.host = .hostPort(host: NWEndpoint.Host(String(host[..<colon])), port: port)
        }
        pairCode = value("-TetherPairCode")
        device = value("-TetherDevice")
        resetPairings = arguments.contains("-TetherResetPairings")
        showStats = arguments.contains("-TetherShowStats")
    }
}
