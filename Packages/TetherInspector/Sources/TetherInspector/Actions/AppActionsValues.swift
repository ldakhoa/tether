import Foundation
import TetherCore

// MARK: Deep link placeholders

/// A link that may hold `{name}` placeholders, such as `myapp://product/{id}`.
public enum DeepLinkTemplate {
    /// The characters a value keeps as they are: RFC 3986's unreserved set. Everything else is
    /// percent-encoded, so a value cannot add a path segment, a query or a fragment.
    static let unreserved = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")

    /// The placeholder names in `template`, in order of first appearance, each once. A name is
    /// letters, digits, `_` and `-`.
    public static func placeholders(in template: String) -> [String] {
        var names: [String] = []
        for match in template.matches(of: pattern) {
            let name = String(match.output.1)
            if !names.contains(name) { names.append(name) }
        }
        return names
    }

    /// `template` with each placeholder replaced by its percent-encoded value. A placeholder
    /// without a value is left as it is.
    public static func substitute(_ template: String, values: [String: String]) -> String {
        template.replacing(pattern) { match in
            let name = String(match.output.1)
            guard let value = values[name] else { return String(match.output.0) }
            return value.addingPercentEncoding(withAllowedCharacters: unreserved) ?? value
        }
    }

    private static var pattern: Regex<(Substring, Substring)> { #/\{([A-Za-z0-9_\-]+)\}/# }
}

// MARK: Permissions

extension PrivacyService {
    /// The name a person reads, e.g. "Location (Always)".
    public var title: String {
        switch self {
        case .all: "All Services"
        case .calendar: "Calendar"
        case .contactsLimited: "Contacts (Limited)"
        case .contacts: "Contacts"
        case .location: "Location (While Using)"
        case .locationAlways: "Location (Always)"
        case .photosAdd: "Photos (Add Only)"
        case .photos: "Photos"
        case .mediaLibrary: "Media Library"
        case .microphone: "Microphone"
        case .motion: "Motion & Fitness"
        case .reminders: "Reminders"
        case .siri: "Siri"
        case .camera: "Camera"
        case .notifications: "Notifications"
        case .notificationsCritical: "Critical Alerts"
        case .photosLimited: "Photos (Limited)"
        case .speech: "Speech Recognition"
        case .faceID: "Face ID"
        case .userTracking: "User Tracking"
        case .homeKit: "HomeKit"
        }
    }

    /// The services supported on `platform`: Android omits iOS-only privacy services (Reminders,
    /// Siri, limited Contacts, add-only Photos).
    public static func cases(for platform: DevicePlatform) -> [PrivacyService] {
        guard platform == .android else { return allCases }
        return [.all, .location, .locationAlways, .contacts, .calendar, .photos, .mediaLibrary, .microphone, .motion]
    }

    /// Platform-idiomatic permission label.
    public func title(for platform: DevicePlatform) -> String {
        guard platform == .android else { return title }
        return switch self {
        case .all: "All Permissions"
        case .photos: "Photos & Videos"
        case .mediaLibrary: "Music & Audio"
        case .motion: "Physical Activity"
        default: title
        }
    }
}

extension PermissionChange {
    public var title: String {
        switch self {
        case .grant: "Grant"
        case .revoke: "Revoke"
        case .reset: "Reset"
        }
    }

    /// The past tense, for the confirmation: "Granted".
    var pastTense: String {
        switch self {
        case .grant: "Granted"
        case .revoke: "Revoked"
        case .reset: "Reset"
        }
    }
}

// MARK: Status bar fields

/// The status bar controls as the tab shows them. Each control maps to one or two fields of a
/// `StatusBarOverride`, and "Real" leaves those fields nil.
public struct StatusBarFields: Hashable, Sendable {
    public enum WiFi: Hashable, Sendable {
        case real, searching, failed
        case bars(Int)
    }

    public enum Cellular: Hashable, Sendable {
        case real, notSupported, searching, failed
        case bars(Int)
    }

    public enum Carrier: Hashable, Sendable {
        case real, none, custom
    }

    /// Empty shows the real time.
    public var time = ""
    public var dataNetwork: StatusBarOverride.DataNetwork?
    public var wifi: WiFi = .real
    public var cellular: Cellular = .real
    public var carrier: Carrier = .real
    /// The name shown when `carrier` is `.custom`.
    public var carrierName = ""
    public var batteryState: StatusBarOverride.BatteryState?
    /// Empty shows the real level.
    public var batteryLevel = ""

    public init() {}

    public init(_ override: StatusBarOverride?) {
        guard let override else { return }
        time = override.time ?? ""
        dataNetwork = override.dataNetwork
        switch (override.wifiMode, override.wifiBars) {
        case (.searching, _): wifi = .searching
        case (.failed, _): wifi = .failed
        case (_, let bars?): wifi = .bars(bars)
        case (.active, nil): wifi = .bars(StatusBarOverride.wifiBarsRange.upperBound)
        case (nil, nil): wifi = .real
        }
        switch (override.cellularMode, override.cellularBars) {
        case (.notSupported, _): cellular = .notSupported
        case (.searching, _): cellular = .searching
        case (.failed, _): cellular = .failed
        case (_, let bars?): cellular = .bars(bars)
        case (.active, nil): cellular = .bars(StatusBarOverride.cellularBarsRange.upperBound)
        case (nil, nil): cellular = .real
        }
        switch override.operatorName {
        case nil: carrier = .real
        case ""?: carrier = .none
        case let name?:
            carrier = .custom
            carrierName = name
        }
        batteryState = override.batteryState
        batteryLevel = override.batteryLevel.map(String.init) ?? ""
    }

    /// Why the fields cannot be applied, or nil.
    public var problem: String? {
        let level = batteryLevel.trimmingCharacters(in: .whitespaces)
        guard !level.isEmpty else { return nil }
        guard let value = Int(level), StatusBarOverride.batteryLevelRange.contains(value) else {
            return "The battery level must be a whole number from 0 to 100."
        }
        return nil
    }

    /// Exactly what the fields show, or nil while `problem` is set.
    public var override: StatusBarOverride? {
        guard problem == nil else { return nil }
        var result = StatusBarOverride()
        let trimmedTime = time.trimmingCharacters(in: .whitespacesAndNewlines)
        result.time = trimmedTime.isEmpty ? nil : trimmedTime
        result.dataNetwork = dataNetwork
        switch wifi {
        case .real: break
        case .searching: result.wifiMode = .searching
        case .failed: result.wifiMode = .failed
        case .bars(let bars):
            result.wifiMode = .active
            result.wifiBars = bars
        }
        switch cellular {
        case .real: break
        case .notSupported: result.cellularMode = .notSupported
        case .searching: result.cellularMode = .searching
        case .failed: result.cellularMode = .failed
        case .bars(let bars):
            result.cellularMode = .active
            result.cellularBars = bars
        }
        switch carrier {
        case .real: break
        case .none: result.operatorName = ""
        case .custom: result.operatorName = carrierName
        }
        result.batteryState = batteryState
        result.batteryLevel = Int(batteryLevel.trimmingCharacters(in: .whitespaces))
        return result
    }
}

extension StatusBarOverride.DataNetwork {
    public var title: String {
        switch self {
        case .hide: "None"
        case .wifi: "Wi-Fi"
        case .threeG: "3G"
        case .fourG: "4G"
        case .lte: "LTE"
        case .lteAdvanced: "LTE-A"
        case .ltePlus: "LTE+"
        case .fiveG: "5G"
        case .fiveGPlus: "5G+"
        case .fiveGUWB: "5G UWB"
        case .fiveGUC: "5G UC"
        }
    }
}

extension StatusBarOverride.BatteryState {
    public var title: String {
        switch self {
        case .charging: "Charging"
        case .charged: "Charged"
        case .discharging: "On Battery"
        }
    }
}

// MARK: Relaunch

/// A language and region from the Relaunch card's short list.
public struct LocaleChoice: Identifiable, Hashable, Sendable {
    public var title: String
    /// A language tag, e.g. "zh-Hans".
    public var language: String
    /// A locale identifier, e.g. "zh_CN".
    public var locale: String
    public var id: String { language + "|" + locale }

    public init(_ title: String, language: String, locale: String) {
        self.title = title
        self.language = language
        self.locale = locale
    }

    /// Languages apps are most often localized into, and two right-to-left ones.
    public static let common: [LocaleChoice] = [
        LocaleChoice("English (US)", language: "en", locale: "en_US"),
        LocaleChoice("English (UK)", language: "en-GB", locale: "en_GB"),
        LocaleChoice("French (France)", language: "fr", locale: "fr_FR"),
        LocaleChoice("German (Germany)", language: "de", locale: "de_DE"),
        LocaleChoice("Spanish (Spain)", language: "es", locale: "es_ES"),
        LocaleChoice("Spanish (Mexico)", language: "es-419", locale: "es_MX"),
        LocaleChoice("Italian (Italy)", language: "it", locale: "it_IT"),
        LocaleChoice("Portuguese (Brazil)", language: "pt-BR", locale: "pt_BR"),
        LocaleChoice("Dutch (Netherlands)", language: "nl", locale: "nl_NL"),
        LocaleChoice("Russian (Russia)", language: "ru", locale: "ru_RU"),
        LocaleChoice("Japanese (Japan)", language: "ja", locale: "ja_JP"),
        LocaleChoice("Korean (South Korea)", language: "ko", locale: "ko_KR"),
        LocaleChoice("Chinese, Simplified (China)", language: "zh-Hans", locale: "zh_CN"),
        LocaleChoice("Chinese, Traditional (Taiwan)", language: "zh-Hant", locale: "zh_TW"),
        LocaleChoice("Hindi (India)", language: "hi", locale: "hi_IN"),
        LocaleChoice("Vietnamese (Vietnam)", language: "vi", locale: "vi_VN"),
        LocaleChoice("Arabic (Saudi Arabia)", language: "ar", locale: "ar_SA"),
        LocaleChoice("Hebrew (Israel)", language: "he", locale: "he_IL"),
    ]
}

/// Time zones for the Relaunch card's menu; any of `TimeZone.knownTimeZoneIdentifiers` can be typed.
public enum CommonTimeZones {
    public static let identifiers = [
        "America/Los_Angeles", "America/New_York", "America/Sao_Paulo", "Europe/London", "Europe/Paris",
        "Africa/Johannesburg", "Asia/Dubai", "Asia/Kolkata", "Asia/Ho_Chi_Minh", "Asia/Tokyo",
        "Australia/Sydney", "Pacific/Auckland", "UTC",
    ]

    /// The identifier `text` names, matched without regard to case, or nil when it names none.
    public static func identifier(matching text: String) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let known = TimeZone.knownTimeZoneIdentifiers + ["UTC", "GMT"]
        if known.contains(trimmed) { return trimmed }
        return known.first { $0.caseInsensitiveCompare(trimmed) == .orderedSame }
    }
}
