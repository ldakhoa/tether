import Foundation

// Decodable shapes of `devicectl --json-output` files (jsonVersion 5, Xcode 27). Every field
// that is not essential is optional: devicectl documents the JSON as versioned and stable, but
// fields appear and disappear between device kinds and connection states.

/// Any JSON value, for the parts of the output whose shape varies (error user info, enum-like
/// objects such as `{"enabled": {"mode": 1}}`).
enum JSONValue: Decodable, Hashable, Sendable {
    case string(String)
    case number(Double)
    case bool(Bool)
    case object([String: JSONValue])
    case array([JSONValue])
    case null

    init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSONValue].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: JSONValue].self))
        }
    }

    subscript(key: String) -> JSONValue? {
        if case .object(let object) = self { return object[key] }
        return nil
    }

    var stringValue: String? {
        switch self {
        case .string(let value): value
        // devicectl wraps user-info values: {"string": "…"}.
        case .object(let object): object["string"]?.stringValue
        default: nil
        }
    }

    var objectKeys: [String] {
        if case .object(let object) = self { return object.keys.sorted() }
        return []
    }
}

/// The envelope every `--json-output` file has.
struct DeviceCtlEnvelope<Result: Decodable>: Decodable {
    struct Info: Decodable {
        var outcome: String?
        var commandType: String?
        var jsonVersion: Int?
        var version: String?
    }

    var info: Info?
    var result: Result?
    var error: DeviceCtlErrorPayload?
}

/// An `NSError` as devicectl serialises it.
struct DeviceCtlErrorPayload: Decodable, Hashable, Sendable {
    var code: Int
    var domain: String
    var userInfo: [String: JSONValue]?

    var localizedDescription: String? { userInfo?["NSLocalizedDescription"]?.stringValue }
    var recoverySuggestion: String? { userInfo?["NSLocalizedRecoverySuggestion"]?.stringValue }
    var failureReason: String? { userInfo?["NSLocalizedFailureReason"]?.stringValue }

    /// 1000: the device is not in CoreDevice's list. 1011: it left the list meanwhile.
    var isUnknownDevice: Bool { domain == "com.apple.dt.CoreDeviceError" && (code == 1000 || code == 1011) }

    /// Descriptions of this error and the errors under it, outermost first.
    var descriptionChain: [String] {
        var result: [String] = []
        if let localizedDescription { result.append(localizedDescription) }
        if let failureReason { result.append(failureReason) }
        if let recoverySuggestion { result.append(recoverySuggestion) }
        var underlying = userInfo?["NSUnderlyingError"]
        var depth = 0
        while let current = underlying, depth < 8 {
            let inner = current["error"] ?? current
            if let text = inner["userInfo"]?["NSLocalizedDescription"]?.stringValue { result.append(text) }
            underlying = inner["userInfo"]?["NSUnderlyingError"]
            depth += 1
        }
        var seen = Set<String>()
        return result.filter { seen.insert($0).inserted }
    }
}

/// Matches any result when only success matters.
struct IgnoredResult: Decodable {}

// MARK: - list devices / info details

struct DeviceListResult: Decodable {
    var devices: [DCDevice]
}

struct DCDevice: Decodable, Hashable, Sendable {
    var identifier: String
    var visibilityClass: String?
    var capabilities: [DCCapability]?
    var properties: DCProperties?
    // Deprecated in favour of `properties`, kept as a fallback.
    var deviceProperties: DCLegacyDeviceProperties?
    var connectionProperties: DCLegacyConnectionProperties?
    var hardwareProperties: DCHardware?

    var hardware: DCHardware? { properties?.hardware ?? hardwareProperties }
    var featureIdentifiers: Set<String> { Set((capabilities ?? []).map(\.featureIdentifier)) }
}

struct DCCapability: Decodable, Hashable, Sendable {
    var featureIdentifier: String
    var name: String?
}

struct DCProperties: Decodable, Hashable, Sendable {
    var connection: DCConnection?
    var hardware: DCHardware?
    var software: DCSoftware?
    var state: DCState?
}

struct DCConnection: Decodable, Hashable, Sendable {
    var pairingState: String?
    /// "connected", "disconnected" (reachable, no tunnel yet) or "unavailable".
    var state: String?
    /// "wired", "localNetwork", "sameMachine"…
    var transportType: String?
    var authenticationType: String?
    var tunnelIPAddressString: String?
}

struct DCHardware: Decodable, Hashable, Sendable {
    var deviceType: String?
    var platform: String?
    var productType: String?
    var marketingName: String?
    /// "physical" or "simulated".
    var reality: String?
    var udid: String?
    var hardwareModel: String?
    var serialNumber: String?
    /// The housing's finish: `{"index": 8}`, or `{"rgb": [51, 102, 153]}`.
    var enclosureColor: JSONValue?
}

struct DCSoftware: Decodable, Hashable, Sendable {
    struct Version: Decodable, Hashable, Sendable {
        var stringValue: String?
    }

    var osVersionNumber: Version?
}

struct DCState: Decodable, Hashable, Sendable {
    var bootState: String?
    /// `{"enabled": {"mode": 1}}`, `{"disabled": {}}`…: the key is the status.
    var developerModeStatus: JSONValue?
    var name: String?
    var visibilityClass: String?
}

struct DCLegacyDeviceProperties: Decodable, Hashable, Sendable {
    var name: String?
    var osVersionNumber: String?
    var bootState: String?
    var developerModeStatus: String?
    var ddiServicesAvailable: Bool?
}

struct DCLegacyConnectionProperties: Decodable, Hashable, Sendable {
    var pairingState: String?
    var transportType: String?
    var tunnelState: String?
    /// The device's address on the CoreDevice tunnel, while the tunnel is up.
    var tunnelIPAddress: String?
}

// MARK: - device info …

struct LockStateResult: Decodable, Hashable, Sendable {
    var passcodeRequired: Bool?
    var unlockedSinceBoot: Bool?
}

struct DisplaysResult: Decodable, Hashable, Sendable {
    struct Display: Decodable, Hashable, Sendable {
        struct Kind: Decodable, Hashable, Sendable {
            struct Integrated: Decodable, Hashable, Sendable {}
            var integrated: Integrated?
        }

        var type: Kind?
        var active: Bool?
        var backlightState: String?
        var bounds: [[Double]]?
        var displayId: Int?
        var uniqueId: String?
        var name: String?
        var primary: Bool?
        var nativeSize: [Double]?
        var pointScale: Double?
        var currentOrientation: String?
        var nativeOrientation: String?
    }

    struct Orientation: Decodable, Hashable, Sendable {
        var currentDeviceOrientation: String?
        var currentDeviceNonFlatOrientation: String?
        var currentDeviceOrientationLocked: Bool?
    }

    var backlightState: String?
    var displays: [Display]?
    var orientation: Orientation?

    var primary: Display? { displays?.first { $0.primary == true } ?? displays?.first }

    var panels: [Display] {
        (displays ?? []).filter { $0.type?.integrated != nil && $0.uniqueId != nil }
    }

    var activePanel: Display? {
        let builtIn = panels
        return builtIn.first { $0.active == true && $0.backlightState == "activeOn" }
            ?? builtIn.first { $0.active == true }
            ?? builtIn.first { $0.backlightState == "activeOn" }
    }

    /// The display to show: on a foldable the one that is on, which need not be the primary one.
    var shown: Display? { activePanel ?? primary }
}

struct AppearanceResult: Decodable, Hashable, Sendable {
    struct Toggle: Decodable, Hashable, Sendable {
        var enabled: Bool?
    }

    var userInterfaceStyle: String?
    /// A display name such as "Large" or "Accessibility Medium".
    var textSize: String?
    var increaseContrast: Bool?
    var reduceMotion: Toggle?
    var reduceTransparency: Toggle?
    var showBorders: Toggle?
    var largerAccessibilitySizesEnabled: Bool?
    var liquidGlassOpacity: Double?
    /// `{"enabled": false}`; when on, the filter's kind is expected under `type` (not yet seen).
    var colorFilter: ColorFilterState?

    struct ColorFilterState: Decodable, Hashable, Sendable {
        var enabled: Bool?
        var type: String?
    }
}

struct OrientationResult: Decodable, Hashable, Sendable {
    var deviceOrientation: String?
    var deviceOrientationNonFlat: String?
    var deviceIsOrientationLocked: Bool?
}

struct AppsResult: Decodable, Hashable, Sendable {
    var apps: [DCApp]
}

struct DCApp: Decodable, Hashable, Sendable {
    var bundleIdentifier: String
    var name: String?
    var version: String?
    var bundleVersion: String?
    /// file URL of the .app bundle on the device.
    var url: String?
    var builtByDeveloper: Bool?
    var defaultApp: Bool?
    var removable: Bool?
    var hidden: Bool?
    var appClip: Bool?
    var internalApp: Bool?
    var containerAccessible: Bool?
}

struct ProcessesResult: Decodable, Hashable, Sendable {
    struct Process: Decodable, Hashable, Sendable {
        var processIdentifier: Int32
        /// file URL of the executable.
        var executable: String?
    }

    var runningProcesses: [Process]
}

struct FilesResult: Decodable, Hashable, Sendable {
    var files: [DCFile]
}

struct DCFile: Decodable, Hashable, Sendable {
    struct Metadata: Decodable, Hashable, Sendable {
        var lastModDate: String?
        var size: Int64?
        var extendedAttributes: [String: String]?
    }

    struct Resources: Decodable, Hashable, Sendable {
        var isDirectory: Bool?
    }

    var name: String
    var relativePath: String?
    var metadata: Metadata?
    var resources: Resources?
}

struct ScreenshotResult: Decodable, Hashable, Sendable {
    var width: Int?
    var height: Int?
    var destination: String?
}

struct LaunchResult: Decodable, Hashable, Sendable {
    struct Process: Decodable, Hashable, Sendable {
        var processIdentifier: Int32?
    }

    var process: Process?
}

struct InstallResult: Decodable, Hashable, Sendable {
    struct Installed: Decodable, Hashable, Sendable {
        var bundleID: String?
        var installationURL: String?
    }

    var installedApplications: [Installed]?
}
