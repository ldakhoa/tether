import Foundation
import TetherCore

/// The standalone host's Recent order. It keeps when each device was last used in its state
/// folder and lists devices as the app's sidebar does when sorted by recent use, so the Recent
/// sort of a paired browser means the same with either host.
actor DeviceRecency {
    private let file: URL
    /// The CoreSimulator device set, to learn what was started or stopped without this daemon.
    private let simulatorDevices: URL?
    /// Device ids to seconds since the reference date.
    private var lastUsed: [String: Double]

    init(file: URL, simulatorDevices: URL?) {
        self.file = file
        self.simulatorDevices = simulatorDevices
        lastUsed = (try? Data(contentsOf: file))
            .flatMap { try? JSONDecoder().decode([String: Double].self, from: $0) } ?? [:]
    }

    /// A booted device is in use now. A stopped simulator was last used when CoreSimulator last
    /// rewrote its record, whichever program started or stopped it.
    func note(_ devices: [DeviceDescriptor], now: Date = .now) {
        var used = lastUsed
        for device in devices {
            let known = used[device.id.rawValue]
            if device.isBooted {
                let time = now.timeIntervalSinceReferenceDate
                if known.map({ time - $0 > 60 }) ?? true { used[device.id.rawValue] = time }
            } else if let changed = recordChange(of: device)?.timeIntervalSinceReferenceDate,
                      known.map({ changed > $0 }) ?? true {
                used[device.id.rawValue] = changed
            }
        }
        guard used != lastUsed else { return }
        lastUsed = used
        // Losing the file costs only the order, so a failed write is not worth stopping for.
        try? JSONEncoder().encode(used).write(to: file, options: .atomic)
    }

    /// Simulators, then devices, then emulators, each with running devices first, then by recent
    /// use, then by name; devices that cannot be used now come last.
    func ordered(_ devices: [DeviceDescriptor], now: Date = .now) -> [DeviceDescriptor] {
        // A list can be asked for before `note` has seen it.
        note(devices, now: now)
        let named = devices.sorted(by: Self.areInNameOrder)
        let sections: [DeviceKind] = [.simulator, .physical, .emulator]
        let bySection = sections.flatMap { kind in named.filter { $0.kind == kind } }
        let usable = sections.flatMap { kind in
            byUse(bySection.filter { $0.kind == kind && $0.state != .unavailable })
        }
        return usable + byUse(bySection.filter { $0.state == .unavailable })
    }

    /// A stable sort: devices used at the same time, or never, keep the order they came in.
    private func byUse(_ devices: [DeviceDescriptor]) -> [DeviceDescriptor] {
        devices.enumerated().sorted { lhs, rhs in
            if lhs.element.isBooted != rhs.element.isBooted { return lhs.element.isBooted }
            let left = lastUsed[lhs.element.id.rawValue] ?? -.infinity
            let right = lastUsed[rhs.element.id.rawValue] ?? -.infinity
            if left != right { return left > right }
            return lhs.offset < rhs.offset
        }.map(\.element)
    }

    private static func areInNameOrder(_ lhs: DeviceDescriptor, _ rhs: DeviceDescriptor) -> Bool {
        if lhs.isBooted != rhs.isBooted { return lhs.isBooted }
        switch lhs.name.localizedStandardCompare(rhs.name) {
        case .orderedAscending: return true
        case .orderedDescending: return false
        case .orderedSame:
            // The same name on several runtimes: newest first.
            switch lhs.osVersion.compare(rhs.osVersion, options: .numeric) {
            case .orderedDescending: return true
            case .orderedAscending: return false
            case .orderedSame: return lhs.id.rawValue < rhs.id.rawValue
            }
        }
    }

    private func recordChange(of device: DeviceDescriptor) -> Date? {
        guard let simulatorDevices, device.kind == .simulator, UUID(uuidString: device.id.rawValue) != nil else { return nil }
        let record = simulatorDevices.appending(path: device.id.rawValue).appending(path: "device.plist")
        return (try? record.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
    }
}
