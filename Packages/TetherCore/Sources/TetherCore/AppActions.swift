import Foundation

// App actions: what a person does to a device to put the app under test into a state. A push
// notification arrives, a permission is already granted or refused, the status bar is tidy for
// a screenshot, the keychain is empty, the app starts in another language.
//
// Opening a link and relaunching an app need nothing new: they are `DeviceSession.openURL` and
// `launchApp` (see `LaunchOverrides`). The rest is `AppActionsSession`, which a session adopts
// when its device can do any of it. The window's App Actions tab works against both.

// MARK: Which actions a device supports

public struct AppActionKinds: OptionSet, Hashable, Sendable {
    public let rawValue: UInt32
    public init(rawValue: UInt32) { self.rawValue = rawValue }

    /// `sendPushNotification(_:to:)`.
    public static let pushNotifications = AppActionKinds(rawValue: 1 << 0)
    /// `changePermission(_:of:for:)`.
    public static let permissions = AppActionKinds(rawValue: 1 << 1)
    /// `statusBarOverride()` and `setStatusBarOverride(_:)`.
    public static let statusBar = AppActionKinds(rawValue: 1 << 2)
    /// `resetKeychain()`.
    public static let keychainReset = AppActionKinds(rawValue: 1 << 3)
    /// `userDefaults(of:in:)`, `setUserDefault(_:forKey:in:of:)` and `removeUserDefault(forKey:in:of:)`.
    public static let userDefaults = AppActionKinds(rawValue: 1 << 4)

    public static let all: AppActionKinds = [.pushNotifications, .permissions, .statusBar, .keychainReset, .userDefaults]
}

// MARK: Push notifications

/// Why a push notification payload cannot be sent.
public enum PushPayloadProblem: Error, Hashable, Sendable, LocalizedError {
    /// The text is not JSON. The associated value is the parser's message.
    case notJSON(String)
    /// The JSON is a list or a single value, not an object.
    case notAnObject
    /// There is no "aps" object at the top level.
    case missingAPS
    /// The payload is larger than `PushPayload.maximumSize`.
    case tooLarge(bytes: Int)

    public var errorDescription: String? {
        switch self {
        case .notJSON(let message):
            "The payload is not valid JSON: \(message)"
        case .notAnObject:
            "The payload must be a JSON object, starting with { and ending with }."
        case .missingAPS:
            "The payload needs an \"aps\" object at the top level."
        case .tooLarge(let bytes):
            "The payload is \(bytes) bytes. A push notification can carry at most \(PushPayload.maximumSize)."
        }
    }
}

/// The rules a remote notification payload has to meet, the same ones Apple's push service applies.
public enum PushPayload {
    /// The most bytes a payload may have.
    public static let maximumSize = 4096

    /// A top-level key a payload may carry to name the app it is for. Xcode's tools read it, and
    /// payload files written for them often have it.
    public static let targetBundleKey = "Simulator Target Bundle"

    /// A payload to start from: an alert with a title and a body, a badge and the default sound.
    public static let example = """
        {
          "aps": {
            "alert": {
              "title": "Hello",
              "body": "This notification was sent from Tether."
            },
            "badge": 1,
            "sound": "default"
          }
        }
        """

    /// What is wrong with `data` as a payload, or nil when it can be sent.
    public static func problem(in data: Data) -> PushPayloadProblem? {
        let value: Any
        do {
            value = try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
        } catch {
            let reason = (error as NSError).userInfo[NSDebugDescriptionErrorKey] as? String
            return .notJSON(reason ?? error.localizedDescription)
        }
        guard let object = value as? [String: Any] else { return .notAnObject }
        guard object["aps"] is [String: Any] else { return .missingAPS }
        guard data.count <= maximumSize else { return .tooLarge(bytes: data.count) }
        return nil
    }

    /// The bundle identifier the payload names under `targetBundleKey`, when it has one.
    public static func targetBundleID(in data: Data) -> String? {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let bundleID = object[targetBundleKey] as? String
        else { return nil }
        let trimmed = bundleID.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

// MARK: Permissions

/// Something an app has to ask the user for. Raw values are the names the platform tools use.
public enum PrivacyService: String, Sendable, Codable, CaseIterable {
    /// Every service below at once.
    case all
    case calendar
    /// Name, phone number and email of chosen contacts only.
    case contactsLimited = "contacts-limited"
    case contacts
    /// Location while the app is in use.
    case location
    /// Location at all times.
    case locationAlways = "location-always"
    /// Adding to the photo library without reading it.
    case photosAdd = "photos-add"
    case photos
    case mediaLibrary = "media-library"
    case microphone
    case motion
    case reminders
    case siri
    case camera
    case notifications
    case notificationsCritical = "notifications-critical"
    case photosLimited = "photos-limited"
    case speech
    case faceID = "face-id"
    case userTracking = "user-tracking"
    case homeKit = "home-kit"
}

/// A recorded app permission decision.
public struct AppPermissionEntry: Codable, Sendable, Equatable {
    public let bundleID: String
    public let service: PrivacyService
    public let authorization: String
    public let authValue: Int?
    public let authVersion: Int?

    public init(bundleID: String, service: PrivacyService, authorization: String, authValue: Int? = nil, authVersion: Int? = nil) {
        self.bundleID = bundleID
        self.service = service
        self.authorization = authorization
        self.authValue = authValue
        self.authVersion = authVersion
    }
}

public struct AppPermissionsSnapshot: Codable, Sendable, Equatable {
    public let entries: [AppPermissionEntry]

    public init(entries: [AppPermissionEntry]) {
        self.entries = entries
    }
}

/// What to do with an app's answer to a permission prompt.
public enum PermissionChange: String, Sendable, Codable, CaseIterable {
    /// Allow, without the app asking.
    case grant
    /// Refuse, without the app asking.
    case revoke
    /// Forget the answer, so the app asks the next time it needs the service.
    case reset
}

// MARK: Status bar

/// What the status bar shows instead of the real time, signal and battery, for screenshots and
/// recordings. A nil field shows the real value. Raw values are the names the platform tools use.
public struct StatusBarOverride: Hashable, Sendable, Codable {
    public enum DataNetwork: String, Sendable, Codable, CaseIterable {
        /// No data network indicator.
        case hide
        case wifi
        case threeG = "3g"
        case fourG = "4g"
        case lte
        case lteAdvanced = "lte-a"
        case ltePlus = "lte+"
        case fiveG = "5g"
        case fiveGPlus = "5g+"
        case fiveGUWB = "5g-uwb"
        case fiveGUC = "5g-uc"
    }

    public enum WiFiMode: String, Sendable, Codable, CaseIterable {
        case searching
        case failed
        case active
    }

    public enum CellularMode: String, Sendable, Codable, CaseIterable {
        case notSupported
        case searching
        case failed
        case active
    }

    public enum BatteryState: String, Sendable, Codable, CaseIterable {
        case charging
        case charged
        case discharging
    }

    public static let wifiBarsRange = 0...3
    public static let cellularBarsRange = 0...4
    public static let batteryLevelRange = 0...100

    /// The clock text, e.g. "9:41". An ISO 8601 date with fractional seconds and an offset
    /// (e.g. "2007-01-09T09:41:00.000-08:00") also sets the date on devices that show one.
    public var time: String?
    public var dataNetwork: DataNetwork?
    public var wifiMode: WiFiMode?
    /// 0 to 3.
    public var wifiBars: Int?
    public var cellularMode: CellularMode?
    /// 0 to 4.
    public var cellularBars: Int?
    /// The carrier's name. An empty string shows none.
    public var operatorName: String?
    public var batteryState: BatteryState?
    /// 0 to 100.
    public var batteryLevel: Int?

    public init(
        time: String? = nil,
        dataNetwork: DataNetwork? = nil,
        wifiMode: WiFiMode? = nil,
        wifiBars: Int? = nil,
        cellularMode: CellularMode? = nil,
        cellularBars: Int? = nil,
        operatorName: String? = nil,
        batteryState: BatteryState? = nil,
        batteryLevel: Int? = nil
    ) {
        self.time = time
        self.dataNetwork = dataNetwork
        self.wifiMode = wifiMode
        self.wifiBars = wifiBars
        self.cellularMode = cellularMode
        self.cellularBars = cellularBars
        self.operatorName = operatorName
        self.batteryState = batteryState
        self.batteryLevel = batteryLevel
    }

    /// True when every field is nil, so nothing is overridden.
    public var isEmpty: Bool { self == StatusBarOverride() }

    /// The same override with bars and battery level brought into their ranges, and a time that
    /// is only white space dropped.
    public func clamped() -> StatusBarOverride {
        var copy = self
        if let time = copy.time?.trimmingCharacters(in: .whitespacesAndNewlines) {
            copy.time = time.isEmpty ? nil : time
        }
        copy.wifiBars = copy.wifiBars.map { Self.clamp($0, to: Self.wifiBarsRange) }
        copy.cellularBars = copy.cellularBars.map { Self.clamp($0, to: Self.cellularBarsRange) }
        copy.batteryLevel = copy.batteryLevel.map { Self.clamp($0, to: Self.batteryLevelRange) }
        return copy
    }

    /// The status bar of Apple's own screenshots: 9:41, full Wi-Fi and cellular signal, no
    /// carrier name, a full battery.
    public static let clean = StatusBarOverride(
        time: "9:41",
        dataNetwork: .wifi,
        wifiMode: .active,
        wifiBars: 3,
        cellularMode: .active,
        cellularBars: 4,
        operatorName: "",
        batteryState: .charged,
        batteryLevel: 100
    )

    private static func clamp(_ value: Int, to range: ClosedRange<Int>) -> Int {
        min(max(value, range.lowerBound), range.upperBound)
    }
}

// MARK: Relaunching in another language or time zone

/// The language, region and time zone an app is started with, in place of the device's own.
/// They last for that launch only and change nothing on the device.
public struct LaunchOverrides: Hashable, Sendable, Codable {
    /// A language tag, e.g. "fr" or "zh-Hans". The app's text is in this language when it has it.
    public var language: String?
    /// A locale identifier, e.g. "fr_FR". Dates, numbers and currency follow it.
    public var locale: String?
    /// A time zone identifier, e.g. "Europe/Paris".
    public var timeZone: String?

    public init(language: String? = nil, locale: String? = nil, timeZone: String? = nil) {
        self.language = language
        self.locale = locale
        self.timeZone = timeZone
    }

    /// True when nothing is overridden.
    public var isEmpty: Bool { Self.value(language) == nil && Self.value(locale) == nil && Self.value(timeZone) == nil }

    /// `options` with these overrides added: the language and locale as the launch arguments
    /// `-AppleLanguages` and `-AppleLocale`, the time zone as the `TZ` environment variable.
    public func applied(to options: AppLaunchOptions = AppLaunchOptions()) -> AppLaunchOptions {
        var options = options
        if let language = Self.value(language) {
            options.arguments += ["-AppleLanguages", "(\(language))"]
        }
        if let locale = Self.value(locale) {
            options.arguments += ["-AppleLocale", locale]
        }
        if let timeZone = Self.value(timeZone) {
            options.environment["TZ"] = timeZone
        }
        return options
    }

    /// Launch options that quit a running copy of the app and start it with these overrides.
    public var relaunchOptions: AppLaunchOptions {
        applied(to: AppLaunchOptions(terminateRunning: true))
    }

    private static func value(_ text: String?) -> String? {
        guard let trimmed = text?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        return trimmed
    }
}

// MARK: Session

/// A session whose device can be put into a state for testing an app. `appActions` says which
/// of the actions work; calling one that is not in it throws `DeviceError.unsupported`.
public protocol AppActionsSession: DeviceSession {
    var appActions: AppActionKinds { get }

    /// Delivers a remote notification to the app, as if a push server had sent it. `payload` is
    /// the JSON a server would send. Throws the `PushPayloadProblem` when the payload cannot be
    /// sent (see `PushPayload.problem(in:)`).
    func sendPushNotification(_ payload: Data, to bundleID: String) async throws

    /// Grants, refuses or forgets an app's access to a service. A nil `bundleID` means every
    /// app and is accepted only with `.reset`. The device may quit the app when it is running.
    func changePermission(_ change: PermissionChange, of service: PrivacyService, for bundleID: String?) async throws

    func listPermissions(for bundleID: String?) async throws -> AppPermissionsSnapshot

    /// What the status bar is overridden with now. Nil when it shows the real values, or when
    /// the device cannot say.
    func statusBarOverride() async throws -> StatusBarOverride?

    /// Makes the status bar show exactly `override`: a field it leaves nil goes back to the real
    /// value. Nil or an empty override removes every override.
    func setStatusBarOverride(_ override: StatusBarOverride?) async throws

    /// Empties the device's keychain, so apps find none of the passwords and tokens they saved.
    func resetKeychain() async throws

    /// What an installed app has saved in its preferences: its own domain first, then each app
    /// group it belongs to that the device can find. A nil `domain` reads them all; a name reads
    /// only that one and throws `UserDefaultsProblem.unknownDomain` when the app has no such
    /// domain. The preferences are read from the files on the device, so what a running app has
    /// changed but not yet written there is not included.
    func userDefaults(of bundleID: String, in domain: String?) async throws -> [DefaultsDomainContents]

    /// Saves `value` under `key`, replacing what was there whatever its type. A nil `domain` is
    /// the app's own. A running app may keep using the value it has loaded: some apps read the
    /// change within a second or two, others only after they are launched again.
    func setUserDefault(_ value: DefaultsValue, forKey key: String, in domain: String?, of bundleID: String) async throws

    /// Deletes `key` and returns whether it existed.
    @discardableResult
    func removeUserDefault(forKey key: String, in domain: String?, of bundleID: String) async throws -> Bool
}

extension AppActionsSession {
    public func listPermissions(for bundleID: String?) async throws -> AppPermissionsSnapshot {
        throw DeviceError.unsupported("listing permissions")
    }

    // A session adopts these only when its device can read an app's preferences; the rest of
    // `AppActionsSession` does not wait for it.
    public func userDefaults(of bundleID: String, in domain: String?) async throws -> [DefaultsDomainContents] {
        throw DeviceError.unsupported("reading an app's preferences")
    }

    public func setUserDefault(_ value: DefaultsValue, forKey key: String, in domain: String?, of bundleID: String) async throws {
        throw DeviceError.unsupported("changing an app's preferences")
    }

    @discardableResult
    public func removeUserDefault(forKey key: String, in domain: String?, of bundleID: String) async throws -> Bool {
        throw DeviceError.unsupported("changing an app's preferences")
    }
}
