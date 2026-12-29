import SwiftUI
import TetherCore

/// The device-wide time zone is separate from the override for one launch in App Actions.
struct TimeZoneRow: View {
    let session: any DeviceSession
    @State private var isEditing = false
    @State private var operation = UtilityOperation()

    var body: some View {
        InspectorRow("Time Zone", systemImage: "clock") {
            Button("Change…") { isEditing = true }
                .controlSize(.small)
                .disabled(operation.isRunning)
                .accessibilityLabel("Change Time Zone")
                .popover(isPresented: $isEditing, arrowEdge: .leading) {
                    TimeZoneEditor(isAndroid: session.device.platform == .android) { zone in
                        isEditing = false
                        Task { await operation.run { try await session.utility("timezone", value: zone) } }
                    }
                }
        }
        UtilityFeedback(operation: operation)
    }
}

private struct TimeZoneEditor: View {
    let isAndroid: Bool
    let apply: (String) -> Void
    @State private var zone = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Device Time Zone").font(.headline)
            HStack {
                TextField("Time Zone", text: $zone, prompt: Text("Asia/Singapore"))
                    .labelsHidden()
                Menu("Common Time Zones", systemImage: "globe") {
                    ForEach(CommonTimeZones.identifiers, id: \.self) { identifier in
                        Button(identifier.replacingOccurrences(of: "_", with: " ")) { zone = identifier }
                    }
                }
                .labelStyle(.iconOnly)
                .fixedSize()
            }
            if !zone.isEmpty && identifier == nil {
                CardNote("Enter a time zone such as Asia/Singapore.", style: .problem)
            } else {
                CardNote(isAndroid
                    ? "Setting a time zone turns off automatic detection. Reset to turn it back on."
                    : "New apps use this time zone until the simulator restarts. Relaunch running apps to apply it.")
            }
            HStack {
                Button("Reset") { apply("reset") }
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Set") { if let identifier { apply(identifier) } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(identifier == nil)
            }
        }
        .padding(14)
        .frame(width: 300)
    }

    private var identifier: String? {
        let value = zone.trimmingCharacters(in: .whitespacesAndNewlines)
        if let known = CommonTimeZones.identifier(matching: value) { return known }
        // Foundation accepts IANA aliases such as Etc/UTC that it omits from its menu.
        guard value.contains("/"), TimeZone(identifier: value) != nil else { return nil }
        return value
    }
}

struct BiometricsCard: View {
    let session: any DeviceSession
    @State private var operation = UtilityOperation()
    let sensors: [SimulatorBiometric]
    @State private var removing: SimulatorBiometric?

    var body: some View {
        InspectorCard("Biometrics") {
            ForEach(sensors, id: \.self) { sensor in
                if sensor != sensors.first { RowDivider() }
                InspectorRow(sensor.name, systemImage: sensor == .faceID ? "faceid" : "touchid") {
                    Menu("Simulate") {
                        Button("Matching Scan") { send(sensor, "match") }
                        Button("Nonmatching Scan") { send(sensor, "nonmatch") }
                        Divider()
                        Button("Enroll") { send(sensor, "enroll") }
                        Button("Remove Enrollment…", role: .destructive) { removing = sensor }
                    }
                    .controlSize(.small)
                    .fixedSize()
                    .accessibilityLabel("Simulate \(sensor.name)")
                    .disabled(operation.isRunning)
                }
            }
            UtilityFeedback(operation: operation)
        }
        .confirmationDialog(
            "Remove \(removing?.name ?? "biometric") enrollment?",
            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
            presenting: removing
        ) { sensor in
            Button("Remove Enrollment", role: .destructive) { send(sensor, "unenroll") }
        } message: { _ in
            Text("Apps on \(session.device.name) will see that biometrics are no longer enrolled.")
        }
    }

    private func send(_ sensor: SimulatorBiometric, _ value: String) {
        PersonInput.shared.note(session.device.id)
        Task { await operation.run { try await session.utility(sensor.rawValue, value: value) } }
    }
}

struct RadioChange {
    enum Radio: String, CaseIterable {
        case wifi, bluetooth, mobileData = "mobile_data", airplane

        var label: (title: String, icon: String) {
            switch self {
            case .wifi: ("Wi-Fi", "wifi")
            case .bluetooth: ("Bluetooth", "antenna.radiowaves.left.and.right")
            case .mobileData: ("Mobile Data", "cellularbars")
            case .airplane: ("Airplane Mode", "airplane")
            }
        }
    }

    let radio: Radio
    let enabled: Bool
    var value: String { enabled ? "on" : "off" }

    var canDisconnect: Bool { (radio == .wifi && !enabled) || (radio == .airplane && enabled) }

    func needsUSB(_ device: DeviceDescriptor) -> Bool { device.connection == .wifi && canDisconnect }
}

struct ConnectivityCard: View {
    let session: any DeviceSession
    @State private var operation = UtilityOperation()
    @State private var pending: RadioChange?

    var body: some View {
        InspectorCard("Connectivity") {
            ForEach(RadioChange.Radio.allCases, id: \.self) { radio in
                if radio != .wifi { RowDivider() }
                InspectorRow(radio.label.title, systemImage: radio.label.icon) {
                    button(RadioChange(radio: radio, enabled: true))
                    button(RadioChange(radio: radio, enabled: false))
                }
            }
            if session.device.connection == .wifi {
                CardNote("Connect over USB to turn Wi-Fi off or Airplane Mode on.").padding(.bottom, 8)
            }
            UtilityFeedback(operation: operation)
        }
        .confirmationDialog(
            "Turn \(pending?.radio.label.title ?? "") \(pending?.value ?? "") for \(session.device.name)?",
            isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
            presenting: pending
        ) { change in
            Button(change.enabled ? "Turn On" : "Turn Off") { send(change) }
        } message: { _ in
            Text("This changes connectivity for the entire device and may interrupt active connections.")
        }
    }

    private func button(_ change: RadioChange) -> some View {
        Button(change.enabled ? "On" : "Off") {
            if change.canDisconnect || session.device.kind == .physical {
                pending = change
            } else {
                send(change)
            }
        }
        .controlSize(.small)
        .accessibilityLabel("Turn \(change.radio.label.title) \(change.value)")
        .disabled(operation.isRunning || change.needsUSB(session.device))
    }

    private func send(_ change: RadioChange) {
        Task { await operation.run { try await session.utility(change.radio.rawValue, value: change.value) } }
    }
}

struct SplitViewCard: View {
    let session: any DeviceSession
    @State private var operation = UtilityOperation()

    var body: some View {
        InspectorCard("Split View") {
            InspectorRow("Layout", systemImage: "rectangle.split.2x1") {
                Button("Status") { perform("status") }
                    .help("Check which apps are visible on each side")
                if session.capabilities.contains(.touch) {
                    Menu("Arrange") {
                        Button("Move App to Left") { perform("left") }
                        Button("Move App to Right") { perform("right") }
                        Button("Swap Sides") { perform("swap") }
                        Divider()
                        Button("Left App Full Screen") { perform("full_left") }
                        Button("Right App Full Screen") { perform("full_right") }
                        Button("Home on Left") { perform("home_left") }
                        Button("Home on Right") { perform("home_right") }
                        if session.device.platform == .iOS {
                            Divider()
                            Button("Pin Pair") { perform("pin") }
                            Button("Unpin and Keep Left App") { perform("unpin") }
                        }
                    }
                    .fixedSize()
                }
            }
            .controlSize(.small)
            .disabled(operation.isRunning)
            UtilityFeedback(operation: operation)
        }
    }

    private func perform(_ action: String) {
        PersonInput.shared.note(session.device.id)
        Task { await operation.run { try await session.controlSplitView(action: action) } }
    }
}
