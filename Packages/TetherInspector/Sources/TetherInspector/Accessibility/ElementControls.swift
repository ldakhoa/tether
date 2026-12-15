import SwiftUI
import TetherCore

struct ElementControls: View {
    let session: any DeviceSession
    let execute: ElementActionHandler

    private enum Mode: String, CaseIterable {
        case check = "Check State"
        case scroll = "Scroll to Element"
        case drag = "Drag and Drop"
        case slider = "Set Slider"
        case gesture = "Two-Finger Gesture"
        case keys = "Send Key Sequence"
        case type = "Type with Layout"
    }

    @State private var mode = Mode.check
    @State private var target = ""
    @State private var input = ""
    @State private var layout = "us"
    @State private var role = ""
    @State private var other = ""
    @State private var predicate = "visible"
    @State private var direction = "down"
    @State private var percent = 50.0
    @State private var gesture = ElementAction.Gesture.tap
    @State private var running: Task<Void, Never>?
    @State private var message: String?
    @State private var failure: String?

    private var action: ElementAction {
        switch mode {
        case .check: .check(element: target, role: role, predicate: predicate)
        case .scroll: .scroll(element: target, role: role, direction: direction, inside: other)
        case .drag: .drag(element: target, role: role, destination: other)
        case .slider: .slider(element: target, role: role, percent: Int(percent))
        case .gesture: .gesture(gesture)
        case .keys: .keys(input)
        case .type: .type(input, layout: layout)
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Picker("Action", selection: $mode) {
                    ForEach(Mode.allCases.filter { isAvailable($0) }, id: \.self) {
                        Text($0.rawValue).tag($0)
                    }
                }
                .onChange(of: mode) { other = ""; input = ""; message = nil; failure = nil }
                if [.check, .scroll, .drag, .slider].contains(mode) {
                    TextField(mode == .drag ? "Starting element" : "Element", text: $target)
                    TextField("Role (optional)", text: $role)
                    Text("Use a label or #identifier. Add a role such as Button to distinguish similar elements.")
                        .foregroundStyle(.secondary).font(.caption).fixedSize(horizontal: false, vertical: true)
                }
                fields
                Button {
                    start(action)
                } label: {
                    Text(mode.rawValue).frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .disabled((try? action.request()) == nil)
            }
            .disabled(running != nil)
            if running != nil {
                HStack {
                    ProgressView().controlSize(.small)
                    Button("Cancel") { running?.cancel() }
                }
            }
            if let failure {
                ErrorBanner(message: failure) { self.failure = nil }
            }
            if let message {
                Text(message).font(.callout).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(12)
        .controlSize(.small)
        .onDisappear { running?.cancel() }
    }

    @ViewBuilder private var fields: some View {
        switch mode {
        case .check:
            Picker("Expected state", selection: $predicate) {
                ForEach(["visible", "hidden", "exists", "absent", "enabled", "disabled", "selected", "focused", "checked", "unchecked"], id: \.self) {
                    Text($0.capitalized).tag($0)
                }
            }
        case .scroll:
            Picker("Direction", selection: $direction) {
                ForEach(["down", "up", "left", "right"], id: \.self) { Text($0.capitalized).tag($0) }
            }
            TextField("Scroll container (optional)", text: $other)
        case .drag:
            TextField("Drop target", text: $other)
        case .slider:
            HStack {
                Slider(value: $percent, in: 0...100, step: 1).accessibilityLabel("Slider percentage")
                Text("\(Int(percent))%").monospacedDigit()
            }
        case .keys:
            TextField("Key sequence", text: $input, prompt: Text("cmd+a delete tab"))
            Text("Separate keys with spaces. Join modifiers with +.").font(.caption).foregroundStyle(.secondary)
        case .type:
            Picker("Keyboard layout", selection: $layout) {
                Text("US").tag("us")
                Text("British").tag("gb")
                Text("French").tag("fr")
                Text("German").tag("de")
            }
            TextField("Text to type", text: $input)
            Text("Match the hardware layout already selected on the device.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        case .gesture:
            Picker("Gesture", selection: $gesture) {
                ForEach(ElementAction.Gesture.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }
        }
    }

    private func isAvailable(_ mode: Mode) -> Bool {
        switch mode {
        case .check: true
        case .keys: session.capabilities.contains(.keyboard)
        case .type: session.device.platform != .android && session.capabilities.contains(.keyboard)
        case .gesture: session.capabilities.contains([.touch, .multiTouch])
        default: session.capabilities.contains(.touch)
        }
    }

    private func start(_ action: ElementAction) {
        guard running == nil else { return }
        message = nil
        failure = nil
        running = Task {
            defer { running = nil }
            do {
                let output = try await execute(session.device.id, action)
                if !Task.isCancelled {
                    message = output
                    input = ""
                }
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }
}
