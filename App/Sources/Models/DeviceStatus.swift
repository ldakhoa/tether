import Foundation
import SwiftUI
import TetherCore

/// The dot next to a device in the sidebar.
enum DeviceStatus: Equatable, Sendable {
    /// A window is showing the device's live screen.
    case live
    /// Starting, or opening the mirror.
    case connecting
    /// Unavailable for a reason the person can fix (locked, not trusted…).
    case needsAttention
    /// Tether cannot reach the device.
    case failed
    /// Not mirrored: shut down, or running without a window showing it.
    case idle

    static func of(
        _ device: DeviceDescriptor,
        isTransitioning: Bool = false,
        mirror: MirrorModel.Phase?,
        isShown: Bool
    ) -> DeviceStatus {
        if isTransitioning && device.state != .shuttingDown { return .connecting }
        switch device.state {
        case .booting:
            return .connecting
        case .shutdown, .shuttingDown:
            return .idle
        case .unavailable:
            let reason = device.unavailabilityReason?.trimmingCharacters(in: .whitespaces) ?? ""
            return reason.isEmpty ? .failed : .needsAttention
        case .booted:
            switch mirror {
            case nil, .idle, .stopped: return .idle
            case .connecting: return isShown ? .connecting : .idle
            case .failed: return .failed
            case .live: return isShown ? .live : .idle
            }
        }
    }

    var color: Color {
        switch self {
        case .live: .green
        case .connecting: .yellow
        case .needsAttention: .orange
        case .failed: .red
        case .idle: .gray
        }
    }

    var title: String {
        switch self {
        case .live: "Live"
        case .connecting: "Connecting"
        case .needsAttention: "Needs Attention"
        case .failed: "Can’t connect"
        case .idle: "Not Mirrored"
        }
    }
}

/// The sidebar's filter: every word must appear in the name, model or OS.
enum DeviceFilter {
    static func matches(_ device: DeviceDescriptor, query: String) -> Bool {
        let words = query.split(whereSeparator: \.isWhitespace)
        guard !words.isEmpty else { return true }
        let haystack = [
            device.name, device.modelName, device.modelIdentifier ?? "",
            device.platform.displayName, device.osVersion, "\(device.platform.displayName) \(device.osVersion)",
        ].joined(separator: " ")
        return words.allSatisfy { haystack.localizedStandardContains($0) }
    }

    static func filter(_ sections: [DeviceSection], query: String) -> [DeviceSection] {
        sections.compactMap { section in
            let devices = section.devices.filter { matches($0, query: query) }
            return devices.isEmpty ? nil : DeviceSection(group: section.group, devices: devices)
        }
    }
}

/// What a person can do about a device being unavailable.
enum UnavailabilityAdvice {
    static func advice(for device: DeviceDescriptor) -> String {
        let reason = device.unavailabilityReason?.lowercased() ?? ""
        let isPhysical = device.kind == .physical
        if reason.contains("developer mode") {
            return "On the device, open Settings › Privacy & Security › Developer Mode, turn it on and restart when asked."
        }
        if reason.contains("trust") || reason.contains("pair") {
            return "Unlock the device and tap Trust when it asks whether to trust this Mac."
        }
        if reason.contains("lock") || reason.contains("passcode") {
            return "Unlock the device, then keep it awake while Tether connects."
        }
        if reason.contains("runtime") || reason.contains("not installed") {
            return "Install the matching platform in Xcode › Settings › Components."
        }
        if reason.contains("disconnect") || reason.contains("not connected") || reason.contains("unreachable") {
            return isPhysical
                ? "Connect the device with a cable, or put it on the same Wi-Fi network as this Mac."
                : "Start the device again."
        }
        return isPhysical
            ? "Unlock the device and check its cable. If it still doesn’t appear, unplug it and plug it in again."
            : "Tether will connect as soon as the device is ready."
    }
}
