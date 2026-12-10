import Foundation
import TetherCore

/// How the sidebar orders devices within a section.
enum DeviceSortOrder: String, CaseIterable, Identifiable, Sendable {
    /// Running devices first, then the most recently used, as Device Hub lists them. Devices
    /// never used follow in name order.
    case recent
    /// Running devices first, then by name.
    case name
    /// Newest OS first, then by name.
    case osVersion

    var id: String { rawValue }

    var title: String {
        switch self {
        case .recent: "Recent"
        case .name: "Name"
        case .osVersion: "Operating System"
        }
    }
}

/// Which kinds of device the sidebar lists.
enum DeviceGroupFilter: String, CaseIterable, Identifiable, Sendable {
    case all, devices, simulators, emulators

    var id: String { rawValue }

    var title: String {
        switch self {
        case .all: "All Devices"
        case .devices: DeviceGroup.devices.title
        case .simulators: DeviceGroup.simulators.title
        case .emulators: DeviceGroup.emulators.title
        }
    }

    func includes(_ group: DeviceGroup) -> Bool {
        switch self {
        case .all: true
        case .devices: group == .devices
        case .simulators: group == .simulators
        case .emulators: group == .emulators
        }
    }
}

/// What the sidebar lists: the usable devices by kind, then everything that cannot be used now
/// in one Unavailable section at the end.
struct SidebarArrangement: Equatable, Sendable {
    /// The key a collapsed Unavailable section is remembered by.
    static let unavailableKey = "unavailable"

    var available: [DeviceSection]
    var unavailable: [DeviceDescriptor]

    static func arrange(
        _ sections: [DeviceSection], query: String, groups: DeviceGroupFilter, order: DeviceSortOrder,
        lastUsed: [DeviceID: Date] = [:]
    ) -> SidebarArrangement {
        let shown = DeviceFilter.filter(sections, query: query).filter { groups.includes($0.group) }
        let available = shown.compactMap { section -> DeviceSection? in
            let devices = sorted(section.devices.filter { $0.state != .unavailable }, by: order, lastUsed: lastUsed)
            return devices.isEmpty ? nil : DeviceSection(group: section.group, devices: devices)
        }
        let unavailable = sorted(shown.flatMap(\.devices).filter { $0.state == .unavailable }, by: order, lastUsed: lastUsed)
        return SidebarArrangement(available: available, unavailable: unavailable)
    }

    /// `devices` as one list in the order the sidebar's Recent sort shows them: section by
    /// section, then the unavailable ones. Remote control sends its clients this order.
    static func recentOrder(of devices: [DeviceDescriptor], lastUsed: [DeviceID: Date]) -> [DeviceDescriptor] {
        let arrangement = arrange(
            DeviceSection.sections(for: devices), query: "", groups: .all, order: .recent, lastUsed: lastUsed)
        return arrangement.available.flatMap(\.devices) + arrangement.unavailable
    }

    /// `.name` keeps the sections' own order (running first, then name).
    private static func sorted(
        _ devices: [DeviceDescriptor], by order: DeviceSortOrder, lastUsed: [DeviceID: Date]
    ) -> [DeviceDescriptor] {
        switch order {
        case .recent:
            // A stable sort over the name order, which also breaks ties between unused devices.
            return devices.enumerated().sorted { lhs, rhs in
                if lhs.element.isBooted != rhs.element.isBooted { return lhs.element.isBooted }
                let (left, right) = (lastUsed[lhs.element.id], lastUsed[rhs.element.id])
                if left != right { return (left ?? .distantPast) > (right ?? .distantPast) }
                return lhs.offset < rhs.offset
            }.map(\.element)
        case .name:
            return devices
        case .osVersion:
            // A stable sort over the name order, so devices on one OS stay in name order.
            return devices.enumerated().sorted { lhs, rhs in
                switch lhs.element.osVersion.compare(rhs.element.osVersion, options: .numeric) {
                case .orderedDescending: true
                case .orderedAscending: false
                case .orderedSame: lhs.offset < rhs.offset
                }
            }.map(\.element)
        }
    }
}

extension DeviceGroup {
    /// The key a collapsed section is remembered by.
    var sectionKey: String {
        switch self {
        case .simulators: "simulators"
        case .devices: "devices"
        case .emulators: "emulators"
        }
    }
}
