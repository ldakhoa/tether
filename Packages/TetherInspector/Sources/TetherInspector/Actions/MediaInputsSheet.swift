import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// A change to one or both camera files, or to the microphone. The simulator keeps the
/// other inputs running. Stop has no file or launch target.
struct MediaInputs {
    enum Mode { case cameras, microphone }
    var mode: Mode = .cameras
    var back: URL?
    var front: URL?
    var microphone: URL?

    var hasFiles: Bool { mode == .cameras ? (back != nil || front != nil) : microphone != nil }

    func apply(to session: any MediaSimulation, launching app: AppInfo? = nil) async throws -> String {
        guard hasFiles else { throw DeviceError.operationFailed("Choose a file first.") }
        guard app?.isSystemApp != true else { throw DeviceError.unsupported("simulated inputs for system apps") }
        let cameras = mode == .cameras
        let inputs = cameras ? [back, front] : [microphone]
        let accessed = inputs.compactMap { $0 }.filter { $0.startAccessingSecurityScopedResource() }
        defer { for url in accessed { url.stopAccessingSecurityScopedResource() } }
        return try await session.simulateMedia(
            back: cameras ? back?.path : nil, front: cameras ? front?.path : nil,
            audio: cameras ? nil : microphone?.path, bundleID: app?.bundleID, stop: false)
    }

    static func stop(on session: any MediaSimulation) async throws -> String {
        try await session.simulateMedia(back: nil, front: nil, audio: nil, bundleID: nil, stop: true)
    }
}

struct MediaInputsSheet: View {
    let session: any MediaSimulation
    let device: DeviceID
    let deviceName: String
    let app: AppInfo?
    @Environment(\.dismiss) private var dismiss
    @State private var files = MediaInputs()
    @State private var operation = UtilityOperation()
    @State private var confirmingLaunch = false
    @State private var confirmingStop = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Camera and Microphone").font(.headline)
            Picker("Input", selection: $files.mode) {
                Text("Camera Files").tag(MediaInputs.Mode.cameras)
                Text("Microphone").tag(MediaInputs.Mode.microphone)
            }
            .labelsHidden()
            .pickerStyle(.segmented)
            .disabled(operation.isRunning)
            InspectorCard {
                if files.mode == .cameras {
                    fileRow("Back Camera", icon: "camera", url: $files.back)
                    RowDivider()
                    fileRow("Front Camera", icon: "camera.rotate", url: $files.front)
                } else {
                    fileRow("Microphone", icon: "mic", url: $files.microphone, audio: true)
                }
            }
            .disabled(operation.isRunning)
            CardNote(files.mode == .cameras
                ? "Choose an image or video for one or both lenses. A shared camera source is replaced. A separate file on the other lens keeps playing."
                : "Choose a PCM WAV file for apps using AVCaptureAudioDataOutput. The camera feeds keep playing.")
            CardNote("Apply updates apps already running with simulated inputs on \(deviceName).")
            UtilityFeedback(operation: operation)
            HStack {
                Button("Stop All…") { confirmingStop = true }
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Apply") { apply() }
                    .disabled(!files.hasFiles)
                if let app, !app.isSystemApp {
                    Button("Launch App…") { confirmingLaunch = true }
                        .disabled(!files.hasFiles)
                        .help("Apply the files and launch \(app.name)")
                }
            }
            .disabled(operation.isRunning)
        }
        .padding(20)
        .frame(width: 460)
        .interactiveDismissDisabled(operation.isRunning)
        .confirmationDialog("Launch \(app?.name ?? "App") with simulated inputs?", isPresented: $confirmingLaunch) {
            Button("Launch") { apply(launching: app) }
        } message: {
            Text("The app will quit if running. The selected files will also reach other apps launched with simulated inputs on \(deviceName).")
        }
        .confirmationDialog("Stop all simulated inputs on \(deviceName)?", isPresented: $confirmingStop) {
            Button("Stop All") {
                Task { await operation.run { try await MediaInputs.stop(on: session) } }
            }
        } message: {
            Text("This stops both cameras and the microphone for all apps using them.")
        }
    }

    private func apply(launching app: AppInfo? = nil) {
        if app != nil { PersonInput.shared.note(device) }
        Task { await operation.run { try await files.apply(to: session, launching: app) } }
    }

    private func fileRow(_ title: String, icon: String, url: Binding<URL?>, audio: Bool = false) -> some View {
        InspectorRow(title, systemImage: icon) {
            if let file = url.wrappedValue {
                RowValue(file.lastPathComponent).help(file.path)
                Button("Remove File", systemImage: "xmark.circle.fill") { url.wrappedValue = nil }
                    .inspectorIconButtons()
                    .accessibilityLabel("Remove \(title) File")
            }
            MediaFileButton(title: title, url: url, audio: audio, operation: operation)
        }
    }
}

private struct MediaFileButton: View {
    let title: String
    @Binding var url: URL?
    let audio: Bool
    let operation: UtilityOperation
    @State private var choosing = false

    private static let cameraTypes = CameraFeedSource.imageExtensions.union(CameraFeedSource.videoExtensions)
        .sorted().compactMap { UTType(filenameExtension: $0) }

    var body: some View {
        Button("Choose…") { choosing = true }
            .accessibilityLabel("Choose \(title) File")
            .fileImporter(isPresented: $choosing, allowedContentTypes: audio ? [.wav] : Self.cameraTypes) { result in
                switch result {
                case .success(let file): url = file
                case .failure(let error): operation.error = describe(error)
                }
            }
            .fileDialogMessage(audio ? "Choose a PCM WAV recording." : "Choose an image or video for the \(title.lowercased()).")
    }
}
