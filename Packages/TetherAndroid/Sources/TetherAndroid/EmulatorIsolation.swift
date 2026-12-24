import Foundation
import TetherCore

/// What keeps an app in a disposable emulator from this Mac's loopback, where the console, adb and
/// gRPC ports of the other emulators listen and perhaps an adb server: an emulator image for
/// development gives a root shell to whoever reaches its adb port, and the guest's `10.0.2.2` is
/// this Mac's loopback. The emulator's process runs in a sandbox that allows everything but
/// connections there, whoever asks inside the guest. A rule in the guest closes its adb daemon to
/// its own apps; Tether's adb does not come that way.
struct EmulatorIsolation: Equatable, Sendable {
    /// Where the emulator reaches its own modem, which it connects to over the loopback.
    let modemPort: Int
    /// Where the network capture proxy of this device listens. No other port would be reachable.
    let proxyPort: Int

    /// Where a Metro bundler listens. An app may load its code from one on this Mac.
    static let metroPort = 8081
    /// Where a name server listens, for a Mac that runs its own.
    static let namePort = 53

    /// Two ports for the emulator on console port `console`, outside those emulators use.
    static func ports(console: Int) -> Self { Self(modemPort: console + 4000, proxyPort: console + 4001) }

    var isFree: Bool { LoopbackSocket.canBind(port: modemPort) && LoopbackSocket.canBind(port: proxyPort) }

    static let sandbox = URL(filePath: "/usr/bin/sandbox-exec")

    /// "localhost" covers every IPv4 address of this Mac itself, and not every IPv6 way to write
    /// one (`::ffff:0.0.0.0`), so the emulator has no IPv6 except to the ports it may reach here.
    /// Both denials name their version: next to one for `ip6`, one for `ip` is not applied to IPv4.
    /// The last rule that matches decides.
    var profile: String {
        "(version 1)(allow default)(deny network-outbound (remote ip4 \"localhost:*\"))"
            + "(deny network-outbound (remote ip6 \"*:*\"))"
            + [modemPort, proxyPort, Self.metroPort, Self.namePort]
            .map { "(allow network-outbound (remote ip \"localhost:\($0)\"))" }.joined()
    }

    /// The arguments of `sandbox` that start `emulator` with `arguments`. A guest that restarts
    /// comes back without its rule, so the emulator ends instead.
    func arguments(emulator: URL, _ arguments: [String]) -> [String] {
        ["-p", profile, emulator.path] + arguments
            + ["-modem-simulator-port", String(modemPort), "-qemu", "-no-reboot"]
    }

    // MARK: Guest

    /// Turns off the app behind the guest's Bluetooth. Its radio is a program of its own that the
    /// emulator reaches over this Mac's loopback, which the sandbox closes. Without it that app
    /// crashes at each start, whether Bluetooth is on or not, and at the second crash Android opens
    /// a dialog that takes the keys of the app under test.
    static let turnBluetoothOff =
        "radio=$(cmd package query-services --brief -a android.bluetooth.IBluetooth | grep -m 1 /); "
        + "[ -n \"$radio\" ] && pm disable-user --user 0 ${radio%%/*} >/dev/null 2>&1"

    private static let closed = "closed"
    private static let asksForAKey = "asks for a key"

    /// Sets the rule where it is missing and reads it back. An image without a way to root says
    /// whether its adb daemon asks for a key, which keeps apps out as well.
    static let guestCommand: String = {
        let script = "for t in iptables ip6tables; do "
            + "$t -w 5 -t raw -C PREROUTING -p tcp --dport 5555 -j DROP 2>/dev/null"
            + " || $t -w 5 -t raw -I PREROUTING -p tcp --dport 5555 -j DROP || exit 1; "
            + "$t -w 5 -t raw -C PREROUTING -p tcp --dport 5555 -j DROP || exit 1; done; echo \(closed)"
        let quoted = AndroidParsing.shellQuoted(script)
        return "if [ \"$(id -u)\" = 0 ]; then sh -c \(quoted); "
            + "elif [ \"$(su 0 id -u 2>/dev/null)\" = 0 ]; then su 0 sh -c \(quoted); "
            + "elif [ \"$(getprop ro.adb.secure)\" = 1 ]; then echo '\(asksForAKey)'; fi"
    }()

    static func isClosed(output: String) -> Bool {
        let answer = output.split(whereSeparator: \.isNewline).last?.trimmingCharacters(in: .whitespaces)
        return answer == closed || answer == asksForAKey
    }

    /// Closes the guest to its own apps. False when it answered that it is not closed.
    static func close(_ emulator: RunningEmulator) async throws -> Bool {
        let adb = try await AdbConnection.connect(
            port: emulator.adbPort, key: AdbKey.load(emulator: emulator.avdName), timeout: .seconds(10))
        defer { adb.close() }
        return isClosed(output: try await adb.shell(guestCommand, timeout: .seconds(30)).output)
    }
}
