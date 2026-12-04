import Foundation
import TetherCore

enum DeviceGroup: Int, CaseIterable, Identifiable, Sendable {
    case simulators
    case devices
    case emulators

    var id: Int { rawValue }

    init(kind: DeviceKind) {
        switch kind {
        case .simulator: self = .simulators
        case .physical: self = .devices
        case .emulator: self = .emulators
        }
    }

    var title: String {
        switch self {
        case .simulators: "Simulators"
        case .devices: "Devices"
        case .emulators: "Android Emulators"
        }
    }
}

struct DeviceSection: Identifiable, Equatable, Sendable {
    let group: DeviceGroup
    let devices: [DeviceDescriptor]
    var id: DeviceGroup { group }

    /// Groups by kind in a fixed order; booted devices first in each group, then by name.
    static func sections(for devices: [DeviceDescriptor]) -> [DeviceSection] {
        let grouped = Dictionary(grouping: devices) { DeviceGroup(kind: $0.kind) }
        return DeviceGroup.allCases.compactMap { group in
            guard let members = grouped[group], !members.isEmpty else { return nil }
            return DeviceSection(group: group, devices: members.sorted(by: areInDisplayOrder))
        }
    }

    private static func areInDisplayOrder(_ lhs: DeviceDescriptor, _ rhs: DeviceDescriptor) -> Bool {
        if lhs.isBooted != rhs.isBooted { return lhs.isBooted }
        switch lhs.name.localizedStandardCompare(rhs.name) {
        case .orderedAscending: return true
        case .orderedDescending: return false
        case .orderedSame:
            // Same name on several runtimes: newest OS first, then a stable tiebreak.
            switch lhs.osVersion.compare(rhs.osVersion, options: .numeric) {
            case .orderedDescending: return true
            case .orderedAscending: return false
            case .orderedSame: return lhs.id.rawValue < rhs.id.rawValue
            }
        }
    }
}
