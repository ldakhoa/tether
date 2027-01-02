import AppKit
import SwiftUI
import TetherCore
import TetherTheme

/// Use the bundled CLI and the app's own socket. The CLI owns parsing, holds, approvals,
/// private evidence and the single-use failure receipt. Never build a shell command.
struct CanvasComparison: Decodable, Sendable {
    /// The picker tag includes the registration, so an inventory refresh cannot
    /// silently select a new owner of an old ID, even while the device is off.
    struct Choice: Hashable, Sendable {
        let id: DeviceID
        let registration: String
        static let empty = Choice(id: "", registration: "")
    }

    struct Row: Identifiable, Sendable {
        let device: DeviceDescriptor
        let registration: String
        let current: @Sendable () -> Bool
        var id: DeviceID { device.id }
        var choice: Choice { Choice(id: id, registration: registration) }

        func matches(_ selected: Choice) -> Bool {
            !registration.isEmpty && choice == selected && current()
        }
    }

    struct Result: Decodable, Sendable {
        struct Target: Decodable, Sendable {
            let deviceId: String
            let eligible: Bool
        }
        struct Step: Decodable, Sendable {
            let status: String
            let durationMs: Int
        }
        struct Problem: Decodable, Sendable { let kind: String }
        let device: String?
        let status: String
        let comparison: Target?
        let steps: [Step]
        let problem: Problem?
        let artifacts: String?

        var failure: String? {
            guard status == "failed", comparison?.eligible == true, problem?.kind == "product",
                  let artifacts else { return nil }
            return URL(filePath: artifacts).appending(path: "failure.json").path(percentEncoded: false)
        }
    }
    struct Difference: Decodable, Sendable { let step: Int }
    let flows: [Result]
    let divergences: [Difference]?

    /// Private flows omit recipient metadata entirely. The CLI labels them
    /// in selection order and they cannot create a failure receipt.
    func matches(_ ids: [DeviceID]) -> Bool {
        guard flows.count == ids.count else { return false }
        return flows.enumerated().allSatisfy { index, flow in
            if let target = flow.comparison { return target.deviceId == ids[index].rawValue }
            return ids.count == 2 && flow.device == "Device \(index + 1)"
        }
    }

    static func unavailableReason(_ endpoint: ServerModel.ClientEndpoint) -> String? {
        switch endpoint {
        case .unavailable: "Device comparison is unavailable in demo mode. Open Tether without --demo to compare devices."
        case .stopped: "To compare devices, choose Enable MCP Server in Settings ▸ Agents."
        case .listening: nil
        }
    }

    static func dispatch(
        endpoint: ServerModel.ClientEndpoint, file: URL, ids: [DeviceID], failure: String?,
        registrations: [String: String], run: ProcessRunner = ProcessRunning.run
    ) async throws -> ProcessOutcome? {
        guard case let .listening(socket) = endpoint else { return nil }
        let command = try request(socket: socket, file: file, ids: ids, failure: failure, registrations: registrations)
        return await run(command)
    }

    private static func request(
        socket: URL, file: URL, ids: [DeviceID], failure: String?, registrations: [String: String]
    ) throws -> ProcessRequest {
        let path = file.path(percentEncoded: false)
        var arguments = ["flow", "run", path, "--no-launch", "--socket", socket.path(percentEncoded: false),
                         "--artifacts", file.deletingLastPathComponent().appending(path: "results").path(percentEncoded: false),
                         "--json"]
        for id in ids { arguments += ["--device", id.rawValue] }
        if let failure {
            arguments += ["--rerun-failed", failure, "--after-reset"]
        } else {
            arguments += ["--each-device", "--exact-devices"]
        }
        let snapshot = try JSONEncoder().encode(registrations)
        return ProcessRequest(
            executable: CommandLineToolInstaller.bundledTool(inAppBundle: Bundle.main.bundleURL),
            arguments: arguments, environment: [
                "HOME": URL.homeDirectory.path(percentEncoded: false),
                "TETHER_CANVAS_REGISTRATIONS": String(decoding: snapshot, as: UTF8.self)
            ],
            timeout: .seconds(600), inheritEnvironment: false
        )
    }
}

struct CanvasComparisonButton: View {
    let canvas: DeviceCanvasModel
    @Environment(AppModel.self) private var model
    @State private var showing = false
    @State private var choices: [CanvasComparison.Choice] = [.empty, .empty]
    @State private var rows: [CanvasComparison.Row] = []
    private var ids: [DeviceID] { choices.map(\.id) }
    @State private var source = ""
    @State private var file: URL?
    @State private var attempts: [CanvasComparison.Result] = []
    @State private var firstDifference: Int?
    @State private var confirmed: String?
    @State private var consumed: Set<String> = []
    @State private var busy = false
    @State private var message: String?

    private var unavailableReason: String? {
        CanvasComparison.unavailableReason(model.server.clientEndpoint)
    }

    var body: some View {
        Button { showing.toggle() } label: {
            Label("Compare Devices", systemImage: "rectangle.split.2x1")
        }
        .buttonStyle(CapsuleIconButtonStyle())
        .help(unavailableReason ?? "Compare Devices")
        .popover(isPresented: $showing) {
            if let unavailableReason {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Compare Devices").font(.headline)
                    Text(unavailableReason).fixedSize(horizontal: false, vertical: true)
                }
                .padding(18).frame(width: 320)
            } else {
                comparison.task { await observeDevices() }
            }
        }
    }

    private func observeDevices() async {
        let registry = model.environment.registry
        for await _ in registry.deviceUpdates() {
            let inventory = await registry.reviewDevices()
            guard !Task.isCancelled else { return }
            rows = inventory.map { .init(device: $0.device, registration: $0.registration, current: $0.current) }
            if let confirmed, !attempts.contains(where: { attempt in
                guard let id = attempt.comparison?.deviceId else { return false }
                return attempt.failure == confirmed && available(DeviceID(id))
            }) {
                self.confirmed = nil
            }
        }
    }

    private var listed: [CanvasComparison.Row] {
        let visible = canvas.comparisonChoices
        return rows.filter { visible.contains($0.device) && $0.current() && !$0.registration.isEmpty }
    }

    private func available(_ id: DeviceID) -> Bool {
        guard canvas.contains(id), let choice = choices.first(where: { $0.id == id }) else { return false }
        return listed.contains { $0.device.isBooted && $0.matches(choice) }
    }

    private var comparison: some View {
        let options = listed
        let changed = choices.contains { selected in
            selected != .empty && !options.contains { $0.matches(selected) }
        }
        let pair = changed ? nil : canvas.comparisonPair(ids)
        let ready = pair?.allSatisfy { $0.isBooted && canvas.contains($0.id) } == true
        let stopped = pair?.filter { !$0.isBooted } ?? []
        return VStack(alignment: .leading, spacing: 12) {
            Text("Compare Devices").font(.headline)
            ForEach(ids.indices, id: \.self) { index in
                Picker("Device \(index + 1)", selection: $choices[index]) {
                    Text("Choose…").tag(CanvasComparison.Choice.empty)
                    if choices[index] != .empty && !options.contains(where: { $0.matches(choices[index]) }) {
                        Text("Choose again…").tag(choices[index]).disabled(true)
                    }
                    ForEach(options) { row in
                        Text("\(row.device.name) · \(row.id.rawValue) · \(row.device.state.rawValue)")
                            .tag(row.choice).disabled(row.id == ids[1 - index])
                    }
                }.disabled(file != nil || busy)
            }
            if changed { Text(file == nil ? "A device changed. Choose it again." : "A device changed. Its result is read-only.") }
            if !ready && file == nil {
                Button(stopped.count == 1 ? "Start \(stopped[0].name) · \(stopped[0].id.rawValue)" : stopped.isEmpty ? "Add Pair" : "Start Both") {
                    canvas.startComparison(choices, rows: listed)
                }.disabled(pair == nil || busy)
            }
            if file == nil {
                Text("Paste reviewed YAML. Both devices start from their current screens.")
                TextEditor(text: $source).font(.body.monospaced()).frame(height: 140)
                Button("Run on Both") { run() }
                    .disabled(!ready || source.isEmpty || busy)
            } else {
                if let firstDifference { Text("First difference at step \(firstDifference)").bold() }
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        ForEach(attempts.indices, id: \.self) { i in
                            result(attempts[i], index: i)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.frame(maxHeight: 300)
                Button("New Comparison") {
                    attempts.removeAll()
                    consumed.removeAll()
                    file = nil
                    firstDifference = nil
                    confirmed = nil
                    message = nil
                }.disabled(busy)
            }
            if busy { ProgressView("Running…").controlSize(.small) }
            if let message { Text(message).foregroundStyle(.secondary) }
        }
        .padding(18).frame(width: 420)
    }

    @ViewBuilder private func result(_ attempt: CanvasComparison.Result, index: Int) -> some View {
        let id = attempt.comparison.map { DeviceID($0.deviceId) } ?? ids[index]
        let current = available(id)
        HStack {
            Text("\(attempt.device ?? id.rawValue) · \(attempt.status)").bold()
            if index >= 2 { Text("Rerun") }
            Spacer()
            Button("Inspect") {
                guard available(id) else { return }
                showing = false
                canvas.select(id)
                canvas.reveal(id)
            }.disabled(!current || busy)
        }
        Text(id.rawValue).font(.caption.monospaced()).textSelection(.enabled)
        ForEach(attempt.steps.indices, id: \.self) { i in
            let step = attempt.steps[i]
            Text("\(i + 1). \(step.status.replacingOccurrences(of: "_", with: " ")) · \(step.durationMs) ms")
                .monospacedDigit()
        }
        if current, let failure = attempt.failure, !consumed.contains(failure) {
            Toggle("I reset this fixture", isOn: Binding(
                get: { confirmed == failure }, set: { confirmed = $0 ? failure : nil }
            ))
            Button("Rerun from Step One") { run(retry: attempt) }
                .disabled(busy || !current || confirmed != failure)
        }
    }

    private func run(retry: CanvasComparison.Result? = nil) {
        guard !busy, unavailableReason == nil else { return }
        let targets: [DeviceID]
        if let retry {
            guard let recipient = retry.comparison else { return }
            let id = DeviceID(recipient.deviceId)
            guard let failure = retry.failure, confirmed == failure, available(id),
                  consumed.insert(failure).inserted else { return }
            targets = [id]
            confirmed = nil
        } else {
            guard file == nil, canvas.comparisonPair(ids) != nil, ids.allSatisfy(available),
                  !source.isEmpty, source.utf8.count <= 1_048_576 else {
                message = "Choose two running devices and a YAML flow up to 1 MB."
                return
            }
            let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
            let snapshot = folder.appending(path: "comparison.yaml")
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false,
                                                        attributes: [.posixPermissions: 0o700])
                try Data(source.utf8).write(to: snapshot, options: .withoutOverwriting)
                file = snapshot
            } catch {
                message = "Could not save a private copy of the flow."
                return
            }
            targets = ids
        }
        guard let file else { return }
        let selected = choices.filter { targets.contains($0.id) }
        busy = true
        message = nil
        Task {
            defer { busy = false }
            let rows = await model.environment.registry.reviewDevices()
            var registrations: [String: String] = [:]
            for choice in selected where rows.contains(where: {
                $0.device.id == choice.id && $0.registration == choice.registration && $0.device.isBooted && $0.current()
            }) {
                registrations[choice.id.rawValue] = choice.registration
            }
            guard registrations.count == targets.count,
                  let outcome = try? await CanvasComparison.dispatch(
                    endpoint: model.server.clientEndpoint, file: file, ids: targets,
                    failure: retry?.failure, registrations: registrations
                  ) else {
                message = "Check the selected devices before starting again."
                return
            }
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            guard !outcome.timedOut,
                  let report = try? decoder.decode(CanvasComparison.self, from: Data(outcome.standardOutput.utf8)),
                  report.matches(targets) else {
                message = "Could not confirm the run. Check the flow, devices and approvals before starting again."
                return
            }
            if retry == nil { firstDifference = report.divergences?.first?.step }
            attempts.append(contentsOf: report.flows)
        }
    }
}
