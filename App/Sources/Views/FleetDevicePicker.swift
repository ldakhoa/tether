import SwiftUI
import TetherCore
import TetherTheme

/// Which simulators and emulators a fleet gets, while someone chooses.
struct FleetDeviceChoice: Equatable {
    /// Also those that are made later.
    var all: Bool
    /// Kept while all are shared, so switching back brings the choice back.
    var chosen: Set<DeviceOffer.Chosen>

    /// - Parameter devices: what was saved; nil is all of them.
    init(_ devices: Set<DeviceOffer.Chosen>?) {
        all = devices == nil
        chosen = devices ?? []
    }

    var devices: Set<DeviceOffer.Chosen>? { all ? nil : chosen }

    /// What is shared of the devices this Mac has now: one that was deleted counts no more.
    func summary(of listed: [DeviceDescriptor]) -> String {
        if all { return "All simulators and emulators, also new ones" }
        return switch listed.compactMap(DeviceOffer.Chosen.init).count(where: chosen.contains) {
        case 0: "No simulators or emulators"
        case 1: "1 simulator or emulator"
        case let count: "\(count) simulators and emulators"
        }
    }
}

/// Rows for a `Form`, so the choice lines up with the fields above it.
struct FleetDevicePicker: View {
    /// A device as the list shows it.
    struct Row: Identifiable, Equatable {
        let id: String
        let name: String
        let detail: String
        /// Nil for an emulator that cannot be told from a later one with its name.
        let choice: DeviceOffer.Chosen?

        /// The simulators and emulators of `devices`. Two that would look the same also show the
        /// end of their identifiers.
        static func rows(_ devices: [DeviceDescriptor]) -> [Row] {
            let virtual = devices.filter { $0.kind != .physical }
            func detail(_ device: DeviceDescriptor) -> String { "\(device.platform.displayName) \(device.osVersion)" }
            let twins = Dictionary(grouping: virtual) { [$0.name, detail($0)] }
            return virtual.map { device in
                let plain = detail(device)
                let isTwin = (twins[[device.name, plain]]?.count ?? 0) > 1
                return Row(
                    id: device.id.rawValue, name: device.name,
                    detail: isTwin ? "\(plain) · …\(device.id.rawValue.suffix(4))" : plain,
                    choice: DeviceOffer.Chosen(device))
            }
        }
    }

    @Binding var choice: FleetDeviceChoice
    @Environment(AppModel.self) private var model

    var body: some View {
        let rows = Row.rows(model.devices.devices)
        Group {
            Picker("Share", selection: $choice.all) {
                Text("All simulators and emulators, also new ones").tag(true)
                Text("Only the ones I choose").tag(false)
            }
            .pickerStyle(.radioGroup)
            if !choice.all {
                if rows.isEmpty {
                    Text("This Mac has no simulators or emulators yet.")
                        .foregroundStyle(.theme.secondaryText)
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(rows) { row in
                                Toggle(isOn: isChosen(row.choice)) {
                                    HStack {
                                        // One line each, as the list's height counts on it.
                                        Text(row.name).lineLimit(1).truncationMode(.middle).help(row.name)
                                        Spacer()
                                        Text(row.detail).foregroundStyle(.theme.secondaryText).fixedSize()
                                    }
                                }
                                .toggleStyle(.checkbox)
                                .disabled(row.choice == nil)
                            }
                        }
                        .padding(.vertical, 4)
                    }
                    .frame(height: min(CGFloat(rows.count) * 24 + 8, 180))
                }
            }
        }
    }

    private func isChosen(_ device: DeviceOffer.Chosen?) -> Binding<Bool> {
        Binding(
            get: { device.map(choice.chosen.contains) ?? false },
            set: { isOn in
                guard let device else { return }
                if isOn { choice.chosen.insert(device) } else { choice.chosen.remove(device) }
            })
    }
}
