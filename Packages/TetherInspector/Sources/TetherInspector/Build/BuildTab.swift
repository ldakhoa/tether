import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// The Build & Run tab: builds an Xcode project for the device, installs it and launches it.
///
/// Give it a model you keep for the session (`init(model:)`), or let it make one
/// (`init(session:service:store:)`); with the second form, put `.id(session.device.id)` on the view.
/// With a `history`, the build history of this Mac follows Build & Run. Keep one history model
/// for the app, so the chosen period and scheme stay when the device changes.
public struct BuildTab: View {
    @State private var model: BuildModel
    private let history: BuildHistoryModel?

    public init(model: BuildModel, history: BuildHistoryModel? = nil) {
        _model = State(initialValue: model)
        self.history = history
    }

    public init(
        session: any DeviceSession,
        service: any BuildService,
        store: any BuildSettingsStore = UserDefaultsBuildSettingsStore(),
        history: BuildHistoryModel? = nil
    ) {
        self.init(model: BuildModel(session: session, service: service, store: store), history: history)
    }

    public var body: some View {
        if model.isSupported {
            BuildContent(model: model, history: history)
        } else if let history {
            // The history needs no device that can install apps.
            BuildHistoryView(model: history)
        } else {
            UnsupportedView(
                title: "Build & Run Unavailable",
                systemImage: "hammer",
                message: "Tether can’t install and launch apps on \(model.session.device.kindPhrase)."
            )
        }
    }
}

private struct BuildContent: View {
    @Bindable var model: BuildModel
    let history: BuildHistoryModel?
    @State private var isChoosingProject = false

    private static let projectTypes: [UTType] = [
        .folder,
        Files.type(forExtension: "xcodeproj", conformingTo: .package),
        Files.type(forExtension: "xcworkspace", conformingTo: .package),
    ]

    private static let androidProjectTypes: [UTType] = [
        .folder,
        Files.type(forExtension: "gradle", conformingTo: .sourceCode),
        Files.type(forExtension: "kts", conformingTo: .sourceCode),
    ]

    private var dialogMessage: String {
        model.isAndroid
            ? "Choose an Android Gradle project folder or settings.gradle."
            : "Choose a project folder, an .xcodeproj or an .xcworkspace."
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                InspectorCard {
                    projectRow
                    RowDivider()
                    schemeRow
                    RowDivider()
                    InspectorRow(model.isAndroid ? "Build Type" : "Configuration", systemImage: "gearshape.2") {
                        InspectorPopUp(
                            model.isAndroid ? "Build Type" : "Configuration",
                            selection: $model.configuration,
                            valueTitle: model.configuration.rawValue
                        ) {
                            ForEach(BuildConfiguration.allCases) { Text($0.rawValue).tag($0) }
                        }
                    }
                }
                .disabled(model.isRunning)
                if let error = model.schemesError {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .symbolRenderingMode(.multicolor)
                        .lineLimit(1...4)
                        .padding(.horizontal, 4)
                }
                buildButton
                if model.phase != .idle {
                    BuildStatusSection(model: model)
                }
                if let history, !model.isAndroid {
                    BuildHistoryView(model: history, scrolls: false)
                        .padding(.top, 12)
                }
            }
            .padding(10)
        }
        .fileImporter(
            isPresented: $isChoosingProject,
            allowedContentTypes: model.isAndroid ? Self.androidProjectTypes : Self.projectTypes
        ) { result in
            if case .success(let url) = result {
                Task { await model.chooseProject(url) }
            }
        }
        .fileDialogMessage(dialogMessage)
        .task { await model.loadSchemes() }
    }

    /// Build & Run, which shows the step under way while it runs; Stop beside it cancels.
    @ViewBuilder
    private var buildButton: some View {
        HStack(spacing: 8) {
            Button {
                model.start()
            } label: {
                HStack(spacing: 6) {
                    if model.isRunning {
                        ProgressView().controlSize(.small)
                        Text("\(model.currentStep?.title ?? "Starting")…")
                    } else {
                        Image(systemName: "play.fill")
                        Text("Build & Run")
                    }
                }
                .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .disabled(!model.canBuild)
            .accessibilityLabel(model.isRunning ? "Build & Run, \(model.currentStep?.title ?? "starting")" : "Build & Run")
            if model.isRunning {
                Button("Stop", systemImage: "stop.fill", role: .cancel) { model.stop() }
                    .labelStyle(.iconOnly)
                    .controlSize(.large)
                    .keyboardShortcut(".", modifiers: .command)
                    .help("Stop the build")
            }
        }
    }

    /// The project's file name in place of the row's name, and Choose… at the trailing edge.
    private var projectRow: some View {
        let url = model.projectURL
        return InspectorRow(
            url?.deletingPathExtension().lastPathComponent ?? "No Project",
            systemImage: url?.pathExtension == "xcworkspace" ? "square.stack.3d.up" : "folder"
        ) {
            Button("Choose…") { isChoosingProject = true }
                .controlSize(.small)
                .fixedSize()
        }
        .foregroundStyle(url == nil ? .secondary : .primary)
        .help(url?.path(percentEncoded: false) ?? dialogMessage)
    }

    private var schemeRow: some View {
        let label = model.isAndroid ? "Module" : "Scheme"
        return InspectorRow(label, systemImage: "list.bullet.rectangle") {
            InspectorPopUp(label, selection: $model.scheme, valueTitle: model.scheme ?? "Automatic") {
                Text("Automatic").tag(String?.none)
                if !model.schemes.isEmpty {
                    Divider()
                    ForEach(model.schemes, id: \.self) { scheme in
                        Text(scheme).tag(String?.some(scheme))
                    }
                }
            }
        }
        .disabled(model.projectURL == nil || model.isLoadingSchemes)
    }
}

private struct BuildStatusSection: View {
    let model: BuildModel
    @State private var showsLog = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch model.phase {
            case .idle:
                EmptyView()
            case .running:
                InspectorCard { steps }
                if let line = model.lastLogLine {
                    Text(line)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                        .truncationMode(.middle)
                }
            case .succeeded(let result):
                Label {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Succeeded in \(Self.format(result.duration))")
                        Text("\(result.scheme) · \(result.bundleID)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                } icon: {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                }
                .padding(.horizontal, 4)
                logDisclosure
            case .failed(let failure):
                VStack(alignment: .leading, spacing: 4) {
                    Text(failure.message)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                    ForEach(Array(failure.details.prefix(8).enumerated()), id: \.offset) { _, detail in
                        Text(detail)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(4)
                            .textSelection(.enabled)
                    }
                    if failure.details.count > 8 {
                        Text("\(failure.details.count - 8) more in the log")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, 4)
                InspectorCard { steps }
                logView
            case .cancelled:
                Label("Stopped", systemImage: "stop.circle")
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 4)
                InspectorCard { steps }
            }
        }
    }

    private var steps: some View {
        ForEach(Array(BuildStep.allCases.enumerated()), id: \.element) { index, step in
            if index > 0 { RowDivider() }
            HStack(spacing: 8) {
                stepIcon(step)
                    .frame(width: 20, height: 16)
                Text(step.title)
                    .foregroundStyle(stepIsPending(step) ? .secondary : .primary)
                Spacer()
            }
            .frame(minHeight: 44)
            .accessibilityElement(children: .combine)
        }
    }

    private func stepIsPending(_ step: BuildStep) -> Bool {
        !model.completedSteps.contains(step) && model.currentStep != step
    }

    @ViewBuilder
    private func stepIcon(_ step: BuildStep) -> some View {
        if model.completedSteps.contains(step) {
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(.green)
                .accessibilityLabel("Done")
        } else if model.currentStep == step {
            switch model.phase {
            case .failed:
                Image(systemName: "xmark.octagon.fill")
                    .foregroundStyle(.red)
                    .accessibilityLabel("Failed")
            case .cancelled:
                Image(systemName: "stop.circle")
                    .foregroundStyle(.secondary)
                    .accessibilityLabel("Stopped")
            default:
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel("In progress")
            }
        } else {
            Image(systemName: "circle.dashed")
                .foregroundStyle(.tertiary)
                .accessibilityLabel("Not started")
        }
    }

    /// The log, shown open below the button after a failure.
    @ViewBuilder
    private var logView: some View {
        if !model.log.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("Build Log").font(.subheadline.weight(.medium)).foregroundStyle(.secondary)
                    Spacer()
                    Button("Copy Log", systemImage: "doc.on.doc") { Pasteboard.copy(model.fullLog) }
                        .labelStyle(.iconOnly)
                        .buttonStyle(.borderless)
                        .help("Copy the build log")
                }
                .padding(.horizontal, 4)
                ReadOnlyTextView(text: model.fullLog)
                    .frame(height: 240)
                    .clipShape(.rect(cornerRadius: 12))
            }
        }
    }

    @ViewBuilder
    private var logDisclosure: some View {
        if !model.log.isEmpty {
            DisclosureGroup(isExpanded: $showsLog) {
                VStack(alignment: .trailing, spacing: 6) {
                    ReadOnlyTextView(text: model.fullLog)
                        .frame(height: 220)
                        .background(.background.secondary, in: .rect(cornerRadius: 4))
                    Button("Copy Log", systemImage: "doc.on.doc") { Pasteboard.copy(model.fullLog) }
                        .controlSize(.small)
                }
            } label: {
                Text("Build Log (\(model.log.count.formatted()) lines)")
            }
        }
    }

    static func format(_ duration: Duration) -> String {
        duration.formatted(.units(allowed: [.minutes, .seconds], width: .abbreviated, fractionalPart: .show(length: 1)))
    }
}
