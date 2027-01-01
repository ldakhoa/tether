import AppKit
import SwiftUI
import TetherCore
import TetherTheme

/// Use the bundled CLI and the app's own socket. The CLI owns parsing, holds, approvals,
/// private evidence and the single-use failure receipt. Never build a shell command.
struct CanvasComparison: Decodable, Sendable {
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

    static func request(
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
    @State private var ids: [DeviceID] = ["", ""]
    @State private var source = ""
    @State private var file: URL?
    @State private var attempts: [CanvasComparison.Result] = []
    @State private var firstDifference: Int?
    @State private var confirmed: String?
    @State private var consumed: Set<String> = []
    @State private var busy = false
    @State private var message: String?

    var body: some View {
        Button { showing.toggle() } label: {
            Label("Compare Devices", systemImage: "rectangle.split.2x1")
        }
        .buttonStyle(CapsuleIconButtonStyle())
        .help("Compare Devices")
        .popover(isPresented: $showing) { comparison }
    }

    private var comparison: some View {
        let pair = canvas.comparisonPair(ids)
        let ready = pair?.allSatisfy { $0.isBooted && canvas.contains($0.id) } == true
        let stopped = pair?.filter { !$0.isBooted } ?? []
        return VStack(alignment: .leading, spacing: 12) {
            Text("Compare Devices").font(.headline)
            ForEach(ids.indices, id: \.self) { index in
                Picker("Device \(index + 1)", selection: $ids[index]) {
                    Text("Choose…").tag(DeviceID(""))
                    ForEach(canvas.comparisonChoices) { device in
                        Text("\(device.name) · \(device.id.rawValue) · \(device.state.rawValue)")
                            .tag(device.id).disabled(device.id == ids[1 - index])
                    }
                }.disabled(file != nil || busy)
            }
            if !ready && file == nil {
                Button(stopped.count == 1 ? "Start \(stopped[0].name)" : stopped.isEmpty ? "Add Pair" : "Start Both") {
                    canvas.startComparison(ids)
                }.disabled(pair == nil || busy)
            }
            if file == nil {
                Text("Paste reviewed YAML. Both devices start from their current screens.")
                TextEditor(text: $source).font(.body.monospaced()).frame(height: 140)
                Button("Run on Both") { run() }
                    .disabled(!ready || source.isEmpty || busy || model.environment.serverAddress == nil)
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
        let available = canvas.contains(id) && canvas.comparisonChoices.contains { $0.id == id && $0.isBooted }
        HStack {
            Text("\(attempt.device ?? id.rawValue) · \(attempt.status)").bold()
            if index >= 2 { Text("Rerun") }
            Spacer()
            Button("Inspect") {
                showing = false
                canvas.select(id)
                canvas.reveal(id)
            }.disabled(!available || busy)
        }
        Text(id.rawValue).font(.caption.monospaced()).textSelection(.enabled)
        ForEach(attempt.steps.indices, id: \.self) { i in
            let step = attempt.steps[i]
            Text("\(i + 1). \(step.status.replacingOccurrences(of: "_", with: " ")) · \(step.durationMs) ms")
                .monospacedDigit()
        }
        if let failure = attempt.failure, !consumed.contains(failure) {
            Toggle("I reset this fixture", isOn: Binding(
                get: { confirmed == failure }, set: { confirmed = $0 ? failure : nil }
            ))
            Button("Rerun from Step One") { run(retry: attempt) }
                .disabled(busy || !available || confirmed != failure)
        }
    }

    private func run(retry: CanvasComparison.Result? = nil) {
        guard !busy, let socket = model.environment.serverAddress else { return }
        let targets: [DeviceID]
        if let retry {
            guard let recipient = retry.comparison else { return }
            let id = DeviceID(recipient.deviceId)
            guard let failure = retry.failure, confirmed == failure, canvas.contains(id),
                  canvas.comparisonChoices.contains(where: { $0.id == id && $0.isBooted }),
                  consumed.insert(failure).inserted else { return }
            targets = [id]
            confirmed = nil
        } else {
            guard file == nil, canvas.comparisonPair(ids)?.allSatisfy({ $0.isBooted && canvas.contains($0.id) }) == true,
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
        busy = true
        message = nil
        Task {
            defer { busy = false }
            let rows = await model.environment.registry.reviewDevices()
            var registrations: [String: String] = [:]
            for row in rows where targets.contains(row.device.id) && row.device.isBooted && row.current() {
                registrations[row.device.id.rawValue] = row.registration
            }
            guard registrations.count == targets.count,
                  let request = try? CanvasComparison.request(
                    socket: socket, file: file, ids: targets, failure: retry?.failure, registrations: registrations
                  ) else {
                message = "Check the selected devices before starting again."
                return
            }
            let outcome = await ProcessRunning.run(request)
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
