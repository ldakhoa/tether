import Foundation

/// A host's Jev switch applies to all iOS Simulator apps. An existing single-app
/// grant stays limited until the user explicitly changes the switch.
public enum JevScope: Equatable, Sendable {
    case off
    case allApps
    case app(String)

    public init(enabled: Bool? = nil, legacyBundleID: String?) {
        if let enabled {
            self = enabled ? .allApps : .off
        } else if let id = legacyBundleID?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !id.lowercased().hasPrefix("com.apple."),
                  id.wholeMatch(of: /[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*/) != nil {
            self = .app(id)
        } else {
            self = .off
        }
    }

    public func permits(_ bundleID: String) -> Bool {
        !bundleID.isEmpty && (self == .allApps || self == .app(bundleID))
    }
}
