import Foundation
import TetherCore

/// get_device_settings and set_device_setting for the demo host, over the fake devices'
/// settings, in the JSON the Mac app sends: appearance, text size, volume, and an Android
/// emulator's battery, network link and cellular radio, and Android's airplane mode. The Mac app accepts
/// more settings and spellings than this; the demo takes what the page sends.
enum DemoDeviceSettings {
    private static let keys: [(name: String, key: DeviceSettingKey)] = [
        ("appearance", .appearance),
        ("text_size", .contentSize),
        ("volume", .volume),
        ("battery_level", .batteryLevel),
        ("charger", .charger),
        ("battery_status", .batteryStatus),
        ("battery_health", .batteryHealth),
        ("network_speed", .networkSpeed),
        ("network_latency", .networkLatency),
        ("cellular_data", .cellularData),
        ("cellular_voice", .cellularVoice),
        ("signal_strength", .signalStrength),
        ("airplane_mode", .airplaneMode),
    ]

    static func read(_ session: any DeviceSession) async throws -> String {
        let state = try await session.settings()
        let support = await session.settingsSupport()
        var settings: [String: Any] = [:]
        settings["location"] = [
            "value": state.simulatedLocation.map { ["latitude": $0.latitude, "longitude": $0.longitude] } as Any? ?? NSNull(),
            "supported": support.isSupported(.simulatedLocation),
            "reason": support.reason(for: .simulatedLocation) as Any? ?? NSNull(),
            "choices": [String](),
        ]
        for (name, key) in keys {
            settings[name] = [
                "value": value(of: key, in: state),
                "supported": support.isSupported(key),
                "reason": support.reason(for: key) as Any? ?? NSNull(),
                "choices": choices(for: key),
            ]
        }
        let object: [String: Any] = [
            "settings": settings, "liquidGlassTintOnly": false,
            "wifiOnInAirplaneMode": state.wifiOnInAirplaneMode, "readError": NSNull(),
        ]
        let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        return String(decoding: data, as: UTF8.self)
    }

    /// The setting a page asked for, or the reason it cannot be read.
    static func setting(_ arguments: [String: Any]) -> Result<DeviceSetting, DemoSettingError> {
        guard let name = arguments["setting"] as? String,
              let key = keys.first(where: { $0.name == name })?.key else {
            return .failure(DemoSettingError("set_device_setting: the demo changes \(keys.map(\.name).joined(separator: ", ")).", isInvalid: false))
        }
        let value = arguments["value"]
        let text = (value as? String)?.trimmingCharacters(in: .whitespaces).lowercased()
        let number = (value as? NSNumber)?.doubleValue ?? text.flatMap(Double.init)
        let setting: DeviceSetting? = switch key {
        case .appearance: text.flatMap(Appearance.init(rawValue:)).map(DeviceSetting.appearance)
        case .contentSize: text.flatMap(ContentSize.init(rawValue:)).map(DeviceSetting.contentSize)
        case .volume: number.flatMap { (0...1).contains($0) ? .volume($0) : nil }
        case .batteryLevel:
            number.flatMap { $0.rounded() == $0 && (0...100).contains($0) ? .batteryLevel(Int($0)) : nil }
        case .charger: text.flatMap(Charger.init(rawValue:)).map(DeviceSetting.charger)
        case .batteryStatus: text.flatMap(BatteryStatus.init(rawValue:)).map(DeviceSetting.batteryStatus)
        case .batteryHealth: text.flatMap(BatteryHealth.init(rawValue:)).map(DeviceSetting.batteryHealth)
        case .networkSpeed: speed(text, number).map(DeviceSetting.networkSpeed)
        case .networkLatency: latency(text, number).map(DeviceSetting.networkLatency)
        case .cellularData: text.flatMap(CellularState.init(rawValue:)).map(DeviceSetting.cellularData)
        case .cellularVoice: text.flatMap(CellularState.init(rawValue:)).map(DeviceSetting.cellularVoice)
        case .signalStrength:
            number.flatMap { value in
                value.rounded() == value && CellularState.signalStrengths.contains(Int(exactly: value) ?? -1)
                    ? .signalStrength(Int(value)) : nil
            }
        case .airplaneMode: (value as? Bool).map(DeviceSetting.airplaneMode)
        default: nil
        }
        guard let setting else {
            return .failure(DemoSettingError("set_device_setting: \(name) cannot be \(value.map { "\($0)" } ?? "empty").", isInvalid: true))
        }
        return .success(setting)
    }

    private static func pair(_ text: String) -> (Substring, Substring)? {
        let parts = text.split(separator: ":", omittingEmptySubsequences: false)
        return parts.count == 2 ? (parts[0], parts[1]) : nil
    }

    private static func speed(_ text: String?, _ number: Double?) -> NetworkSpeed? {
        let speed: NetworkSpeed? = if let number {
            NetworkSpeed(uploadKbps: number, downloadKbps: number)
        } else if let text, let preset = NetworkSpeed.preset(text) {
            preset
        } else if let text, let (up, down) = pair(text), let up = Double(up), let down = Double(down) {
            NetworkSpeed(uploadKbps: up, downloadKbps: down)
        } else {
            nil
        }
        return speed?.isValid == true ? speed : nil
    }

    private static func latency(_ text: String?, _ number: Double?) -> NetworkLatency? {
        let latency: NetworkLatency? = if let number, number.rounded() == number, let ms = Int(exactly: number) {
            NetworkLatency(minimumMilliseconds: ms, maximumMilliseconds: ms)
        } else if let text, let preset = NetworkLatency.preset(text) {
            preset
        } else if let text, let (min, max) = pair(text), let min = Int(min), let max = Int(max) {
            NetworkLatency(minimumMilliseconds: min, maximumMilliseconds: max)
        } else {
            nil
        }
        return latency?.isValid == true ? latency : nil
    }

    private static func value(of key: DeviceSettingKey, in state: DeviceSettingsState) -> Any {
        let value: Any? = switch key {
        case .appearance: state.appearance?.rawValue
        case .contentSize: state.contentSize?.rawValue
        case .volume: state.volume
        case .batteryLevel: state.batteryLevel
        case .charger: state.charger?.rawValue
        case .batteryStatus: state.batteryStatus?.rawValue
        case .batteryHealth: state.batteryHealth?.rawValue
        case .networkSpeed: state.networkSpeed.map {
            ["preset": $0.presetName as Any? ?? NSNull(), "upload_kbps": $0.uploadKbps, "download_kbps": $0.downloadKbps]
        }
        case .networkLatency: state.networkLatency.map {
            ["preset": $0.presetName as Any? ?? NSNull(), "minimum_ms": $0.minimumMilliseconds, "maximum_ms": $0.maximumMilliseconds]
        }
        case .cellularData: state.cellularData?.rawValue
        case .cellularVoice: state.cellularVoice?.rawValue
        case .signalStrength: state.signalStrength
        case .airplaneMode: state.airplaneMode
        default: nil
        }
        return value ?? NSNull()
    }

    private static func choices(for key: DeviceSettingKey) -> [String] {
        switch key {
        case .appearance: Appearance.allCases.map(\.rawValue)
        case .contentSize: ContentSize.allCases.map(\.rawValue)
        case .charger: Charger.allCases.map(\.rawValue)
        case .batteryStatus: BatteryStatus.allCases.map(\.rawValue)
        case .batteryHealth: BatteryHealth.allCases.map(\.rawValue)
        case .networkSpeed: NetworkSpeed.presets.map(\.name)
        case .networkLatency: NetworkLatency.presets.map(\.name)
        case .cellularData, .cellularVoice: CellularState.allCases.map(\.rawValue)
        default: []
        }
    }
}

struct DemoSettingError: Error {
    let message: String
    /// The value was wrong, rather than the setting unknown to the demo.
    let isInvalid: Bool

    init(_ message: String, isInvalid: Bool) {
        self.message = message
        self.isInvalid = isInvalid
    }
}
