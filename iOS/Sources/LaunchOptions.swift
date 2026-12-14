import CoreGraphics
import Foundation
import Network

/// Launch arguments for automation (UI tests, the live check). None are needed for normal use.
///
///   -TetherDemo                  open the demo's made-up Mac (`DemoMac`) at once, as Try the Demo
///                                does; with -TetherDevice, open that device of it
///   -TetherHost <host:port>      connect to this address instead of the Mac found over Bonjour
///   -TetherPairCode <code>       pair with that Mac (or the only one found) using this code
///   -TetherDevice <name or id>   open this device once connected
///   -TetherResetPairings         forget every paired Mac and this device's key first
///   -TetherShowStats             show frame rate and latency over the mirror
///   -TetherDemoDeviceFailure     make every boot and shutdown fail after a second, without asking
///                                the Mac (in the demo, after its usual wait), to show how a
///                                failure looks (pictures, UI tests)
///
/// The self-check (`SelfCheck.swift`) is for Scripts/live-check-ios.sh and starts only with
/// `-TetherSelfCheck`. It pairs with -TetherPairCode (or reconnects when there is none), opens
/// -TetherDevice, prints TETHER-CHECK lines to standard output and ends the app's process:
///
///   -TetherSelfCheck             run the self-check instead of waiting for a person
///   -TetherSelfCheckMac <name>   with no -TetherHost: use the Mac advertising this name
///   -TetherSelfCheckTap <x>,<y>  where to tap on the device's screen, 0…1 (default: the Settings
///                                icon of an iPhone 17 Home Screen)
///   -TetherSelfCheckPause <s>    seconds to wait after the tap and after Home, for the script
///                                to look at the device (default 4)
struct LaunchOptions: Sendable {
    var host: NWEndpoint?
    var pairCode: String?
    var device: String?
    var demo = false
    var resetPairings = false
    var showStats = false
    var demoDeviceFailure = false
    var selfCheck = false
    var selfCheckMac: String?
    var selfCheckTap = CGPoint(x: 0.846, y: 0.497)
    var selfCheckPause = 4.0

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
        demo = arguments.contains("-TetherDemo")
        resetPairings = arguments.contains("-TetherResetPairings")
        showStats = arguments.contains("-TetherShowStats")
        demoDeviceFailure = arguments.contains("-TetherDemoDeviceFailure")
        selfCheck = arguments.contains("-TetherSelfCheck")
        selfCheckMac = value("-TetherSelfCheckMac")
        if let tap = value("-TetherSelfCheckTap") {
            let parts = tap.split(separator: ",").compactMap { Double($0) }
            if parts.count == 2, parts.allSatisfy({ (0...1).contains($0) }) { selfCheckTap = CGPoint(x: parts[0], y: parts[1]) }
        }
        if let pause = value("-TetherSelfCheckPause").flatMap(Double.init), pause >= 0 { selfCheckPause = pause }
    }
}
