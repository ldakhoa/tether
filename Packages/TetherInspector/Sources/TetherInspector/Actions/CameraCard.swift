import AppKit
import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// The Camera card: choose what a simulator's camera shows and launch the target app with it.
///
/// The camera's state lives in the device session, so a fresh model each time the tab appears
/// shows the same source.
struct CameraCard: View {
    let model: AppActionsModel
    @State private var camera: CameraFeedModel

    init(model: AppActionsModel) {
        self.model = model
        _camera = State(initialValue: CameraFeedModel(session: model.session))
    }

    var body: some View {
        ActionCard("Camera", unsupportedReason: camera.unsupportedReason) {
            InspectorRow("Source", systemImage: "camera") {
                InspectorPopUp("Camera Source", selection: choice, valueTitle: camera.isChanging ? "Changing…" : camera.choice.title) {
                    Text("Off").tag(CameraFeedModel.Choice.off)
                    Divider()
                    Text("Placeholder").tag(CameraFeedModel.Choice.placeholder)
                    Text("Image…").tag(CameraFeedModel.Choice.image)
                    Text("Video…").tag(CameraFeedModel.Choice.video)
                    Text("Mac Camera").tag(CameraFeedModel.Choice.macCamera)
                        .selectionDisabled(camera.cameras.isEmpty)
                }
            }
            sourceDetailRow
            RowDivider()
            InspectorRow("Preview Mirroring", systemImage: "arrow.left.and.right.righttriangle.left.righttriangle.right") {
                InspectorPopUp("Preview Mirroring", selection: mirrorMode, valueTitle: camera.status.mirrorMode.rawValue.capitalized) {
                    ForEach(CameraMirrorMode.allCases, id: \.self) { mode in
                        Text(mode.rawValue.capitalized).tag(mode)
                    }
                }
            }
            if camera.choice != .off {
                RowDivider()
                previewRow
            }
            RowDivider()
            VStack(alignment: .leading, spacing: 8) {
                if let problem = camera.problemText {
                    CardNote(problem, style: .problem)
                }
                Button {
                    guard let app = model.targetApp else { return }
                    Task { await camera.launch(app) }
                } label: {
                    Text("Launch \(model.targetApp?.name ?? "App") with Camera")
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(model.targetApp == nil || camera.isLaunching)
                .help("Quit the app if it runs and start it with this camera.")
                CardNote("Only apps Tether launches with the camera see it; system apps such as Camera don’t. Changing the source reaches a running app at once.")
            }
            .padding(.vertical, 10)
            launchStatus
        }
        .task(id: model.session.device.id) { await camera.watch() }
    }

    // MARK: Rows

    @ViewBuilder private var sourceDetailRow: some View {
        switch camera.status.source {
        case .image(let url), .video(let url):
            RowDivider()
            InspectorRow(url.lastPathComponent, systemImage: camera.choice == .video ? "film" : "photo") {
                Button("Choose…") { chooseFile(camera.choice == .video ? .video : .image) }
                    .controlSize(.small)
                    .help("Choose another file")
            }
            .help(url.path)
        case .macCamera:
            RowDivider()
            InspectorRow("Mac Camera", systemImage: "web.camera") {
                InspectorPopUp("Mac Camera", selection: macCamera, valueTitle: camera.sourceTitle) {
                    ForEach(camera.cameras) { mac in
                        Text(mac.name).tag(Optional(mac.id))
                    }
                }
            }
        case nil:
            EmptyView()
        }
    }

    private var previewRow: some View {
        HStack(alignment: .center, spacing: 10) {
            Group {
                if let preview = camera.preview {
                    Image(decorative: preview, scale: 1)
                        .resizable()
                        .aspectRatio(contentMode: .fit)
                } else {
                    Rectangle().fill(.black)
                        .aspectRatio(CGFloat(max(camera.status.width, 9)) / CGFloat(max(camera.status.height, 16)), contentMode: .fit)
                }
            }
            .frame(height: 96)
            .clipShape(.rect(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
            .accessibilityLabel("What the camera shows")
            VStack(alignment: .leading, spacing: 2) {
                Text("\(camera.status.width) × \(camera.status.height) portrait")
                    .font(.callout)
                Text("Back and front camera")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 10)
    }

    @ViewBuilder private var launchStatus: some View {
        switch camera.launchStatus {
        case nil:
            EmptyView()
        case .running:
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text("Launching…")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .padding(.bottom, 8)
            .accessibilityElement(children: .combine)
        case .succeeded(let message):
            Label {
                Text(message)
                    .font(.callout)
                    .lineLimit(2)
                    .truncationMode(.middle)
            } icon: {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
            }
            .padding(.bottom, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
        case .failed(let message):
            ErrorBanner(message: message) { camera.dismissLaunchStatus() }
                .padding(.horizontal, -10)
                .padding(.top, -6)
        }
    }

    // MARK: Choosing

    private var choice: Binding<CameraFeedModel.Choice> {
        Binding(
            get: { camera.choice },
            set: { choice in
                switch choice {
                case .off: Task { await camera.turnOff() }
                case .placeholder: Task { await camera.usePlaceholder() }
                case .image: chooseFile(.image)
                case .video: chooseFile(.video)
                case .macCamera: Task { await camera.useMacCamera(id: camera.macCameraID) }
                }
            }
        )
    }

    private var mirrorMode: Binding<CameraMirrorMode> {
        Binding(
            get: { camera.status.mirrorMode },
            set: { mode in Task { await camera.setMirrorMode(mode) } }
        )
    }

    private var macCamera: Binding<String?> {
        Binding(
            get: { camera.macCameraID },
            set: { id in Task { await camera.useMacCamera(id: id) } }
        )
    }

    private enum FileKind { case image, video }

    private func chooseFile(_ kind: FileKind) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        let extensions = kind == .image ? CameraFeedSource.imageExtensions : CameraFeedSource.videoExtensions
        panel.allowedContentTypes = extensions.sorted().compactMap { UTType(filenameExtension: $0) }
        panel.message = kind == .image ? "Choose an image for the simulator camera" : "Choose a video for the simulator camera to play in a loop"
        panel.prompt = "Show"
        panel.begin { response in
            guard response == .OK, let url = panel.url else { return }
            Task { await camera.useFile(url) }
        }
    }
}

extension CameraFeedModel.Choice {
    var title: String {
        switch self {
        case .off: "Off"
        case .placeholder: "Placeholder"
        case .image: "Image"
        case .video: "Video"
        case .macCamera: "Mac Camera"
        }
    }
}
