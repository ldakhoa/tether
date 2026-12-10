import Foundation
import TetherCore

/// The emulator console's `network`, `power` and `gsm` commands, as text to send and replies to read.
/// Kept apart from the connection so tests can check them without an emulator.
enum EmulatorConsoleCommands {
    // MARK: Network link

    /// `network speed <preset>` or `network speed <upload>:<download>` in kbps.
    static func speed(_ speed: NetworkSpeed) -> String {
        if let preset = speed.presetName { return "network speed \(preset)" }
        return "network speed \(number(speed.uploadKbps)):\(number(speed.downloadKbps))"
    }

    /// `network delay <preset>` or `network delay <minimum>:<maximum>` in milliseconds.
    static func delay(_ latency: NetworkLatency) -> String {
        if let preset = latency.presetName { return "network delay \(preset)" }
        return "network delay \(latency.minimumMilliseconds):\(latency.maximumMilliseconds)"
    }

    /// Reads `network status`:
    ///
    ///     Current network status:
    ///       download speed:   173000000 bits/s (21118.2 KB/s)
    ///       upload speed:      58000000 bits/s (7080.1 KB/s)
    ///       minimum latency:  0 ms
    ///       maximum latency:  0 ms
    ///
    /// A speed of 0 is no limit. Nil when a line is missing.
    static func networkStatus(_ text: String) -> (speed: NetworkSpeed, latency: NetworkLatency)? {
        func value(_ label: String) -> Double? {
            for line in text.split(whereSeparator: \.isNewline) {
                let trimmed = line.trimmingCharacters(in: .whitespaces)
                guard trimmed.lowercased().hasPrefix(label + ":") else { continue }
                let rest = trimmed.dropFirst(label.count + 1).trimmingCharacters(in: .whitespaces)
                return rest.split(separator: " ").first.flatMap { Double($0) }
            }
            return nil
        }
        guard let download = value("download speed"), let upload = value("upload speed"),
            let minimum = value("minimum latency"), let maximum = value("maximum latency")
        else { return nil }
        // bits/s to kbps, to a tenth, so 14400 bits/s reads as the 14.4 kbps it was set to.
        func kbps(_ bits: Double) -> Double { (bits / 100).rounded() / 10 }
        return (
            NetworkSpeed(uploadKbps: kbps(upload), downloadKbps: kbps(download)),
            NetworkLatency(minimumMilliseconds: Int(minimum), maximumMilliseconds: Int(maximum))
        )
    }

    /// `14.4`, `500`.
    private static func number(_ value: Double) -> String {
        value == value.rounded() ? String(Int(value)) : String(format: "%.1f", value)
    }

    // MARK: Cellular radio

    /// The console command for one cellular setting; nil for any other setting.
    static func cellular(_ setting: DeviceSetting) -> String? {
        switch setting {
        case .cellularData(let state): "gsm data \(state.rawValue)"
        case .cellularVoice(let state): "gsm voice \(state.rawValue)"
        case .signalStrength(let level):
            "gsm signal-profile \(min(max(level, CellularState.signalStrengths.lowerBound), CellularState.signalStrengths.upperBound))"
        default: nil
        }
    }

    /// Reads `gsm status`:
    ///
    ///     gsm voice state: home
    ///     gsm data state:  home
    ///
    /// The console calls `off` "unregistered". A state it cannot name reads as nil.
    static func cellularStatus(_ text: String) -> (data: CellularState?, voice: CellularState?) {
        func state(_ label: String) -> CellularState? {
            for line in text.split(whereSeparator: \.isNewline) {
                let trimmed = line.trimmingCharacters(in: .whitespaces).lowercased()
                guard trimmed.hasPrefix(label + ":") else { continue }
                let word = trimmed.dropFirst(label.count + 1).trimmingCharacters(in: .whitespaces)
                return word == "unregistered" ? .off : CellularState(rawValue: word)
            }
            return nil
        }
        return (data: state("gsm data state"), voice: state("gsm voice state"))
    }

    // MARK: Calls, messages and the fingerprint sensor

    /// Lifts the finger that `finger touch` put on the sensor.
    static let liftFinger = "finger remove"

    /// The console command for one event; nil when its number, message or finger is outside the
    /// limits, so nothing typed can reach the console as a command of its own.
    static func event(_ event: EmulatorEvent) -> String? {
        guard event.isValid else { return nil }
        return switch event {
        case .incomingCall(let number): "gsm call \(number)"
        case .endCall(let number): "gsm cancel \(number)"
        case .incomingSMS(let number, let text): "sms send \(number) \(escaped(text))"
        case .fingerprintTouch(let finger): "finger touch \(finger)"
        }
    }

    /// A message as `sms send` reads it: one line, with `\\` and `\n` for a backslash and a
    /// newline, and a character beyond the first plane (most emoji) as its two UTF-16 units,
    /// which is the only way it arrives whole.
    private static func escaped(_ text: String) -> String {
        var result = ""
        for scalar in text.unicodeScalars {
            switch scalar {
            case "\\": result += "\\\\"
            case "\n": result += "\\n"
            case _ where scalar.value > 0xFFFF:
                for unit in scalar.utf16 { result += String(format: "\\u%04x", unit) }
            default: result.unicodeScalars.append(scalar)
            }
        }
        return result
    }

    // MARK: Battery

    /// What `power display` reports:
    ///
    ///     AC: online
    ///     status: Charging
    ///     health: Good
    ///     present: true
    ///     capacity: 100

    static func battery(_ text: String) -> EmulatorController.Battery? {
        var values: [String: String] = [:]
        for line in text.split(whereSeparator: \.isNewline) {
            let parts = line.split(separator: ":", maxSplits: 1)
            guard parts.count == 2 else { continue }
            values[parts[0].trimmingCharacters(in: .whitespaces).lowercased()] =
                parts[1].trimmingCharacters(in: .whitespaces).lowercased()
        }
        guard let capacity = values["capacity"].flatMap(Int.init) else { return nil }
        let status: BatteryStatus =
            switch values["status"] {
            case "charging": .charging
            case "discharging": .discharging
            case "not charging", "not-charging": .notCharging
            case "full": .full
            default: .unknown
            }
        let health: BatteryHealth =
            switch values["health"] {
            case "overheat", "overheated": .overheat
            case "dead": .dead
            case "overvoltage", "over voltage": .overvoltage
            case "failure", "unspecified failure", "failed": .failure
            default: .good
            }
        return EmulatorController.Battery(
            level: capacity, charger: values["ac"] == "online" ? .ac : .none, status: status, health: health)
    }

    /// The console command for one battery setting; nil for any other setting.
    static func power(_ setting: DeviceSetting) -> String? {
        switch setting {
        case .batteryLevel(let level): "power capacity \(min(max(level, 0), 100))"
        case .charger(.ac): "power ac on"
        case .charger(.none): "power ac off"
        case .batteryStatus(let status): "power status \(status.rawValue)"
        case .batteryHealth(let health): "power health \(health.rawValue)"
        default: nil
        }
    }
}
