import SwiftUI

/// The canvas and selection path, including loading, connection and relaunch states.
struct CanvasDetail: View {
    @Bindable var model: ViewInspectorModel

    var body: some View {
        switch model.state {
        case .loading:
            ContentUnavailableView {
                ProgressView()
                    .controlSize(.large)
            } description: {
                Text("Reading the view hierarchy…")
            }
        case .loaded:
            VStack(spacing: 0) {
                PathBar(model: model)
                Divider()
                if let note = model.note {
                    SnapshotNoteBar(
                        note: note, actionState: model.actionState,
                        perform: { model.perform($0) }, dismiss: { model.dismissNote() })
                    Divider()
                }
                CanvasRepresentable(model: model)
                    .overlay(alignment: .topTrailing) {
                        if model.isReloading || model.isLoadingImages {
                            ProgressView()
                                .controlSize(.small)
                                .padding(10)
                                .help(model.isReloading ? "Reloading" : "Loading the views' images")
                        }
                    }
            }
        case .noTarget(let message):
            ContentUnavailableView {
                Label("No App to Inspect", systemImage: "app.dashed")
            } description: {
                Text(message)
            } actions: {
                Button("Try Again") { model.reload() }
            }
        case .inBackground(let name, let message):
            ContentUnavailableView {
                Label("\(name) Is in the Background", systemImage: "moon.zzz")
            } description: {
                Text(message)
            } actions: {
                Button("Try Again") { model.reload() }
            }
        case .failed(let message):
            ContentUnavailableView {
                Label("The Views Could Not Be Read", systemImage: "exclamationmark.triangle")
            } description: {
                Text(message)
            } actions: {
                Button("Try Again") { model.reload() }
            }
        case .deviceNotRunning:
            ContentUnavailableView(
                "Device Not Running", systemImage: "iphone.slash",
                description: Text("Start \(model.deviceName) to inspect its views."))
        case .relaunchOffered(let action):
            RelaunchOfferView(
                action: action, actionState: model.actionState, relaunch: { model.perform(action) },
                showElements: { model.showElementsInstead() })
        }
    }
}

/// Fills the canvas when the app's views can be read only once Tether relaunches it: asks to
/// relaunch it, and offers its accessibility elements instead. While relaunching it shows what is
/// happening; after a failure, why, with both choices still there.
struct RelaunchOfferView: View {
    let action: ViewSnapshotAction
    var actionState: ViewInspectorModel.ActionState = .idle
    var relaunch: () -> Void = {}
    var showElements: () -> Void = {}

    var body: some View {
        ContentUnavailableView {
            Label("Relaunch \(action.subjectName) to Inspect Its Views", systemImage: "arrow.counterclockwise.circle")
        } description: {
            Text(
                "Tether reads an app’s views when it launches the app itself. \(action.subjectName) will quit and open again; unsaved state in it is lost."
            )
        } actions: {
            VStack(spacing: 10) {
                if case .running(let progress) = actionState {
                    HStack(spacing: 6) {
                        ProgressView()
                            .controlSize(.small)
                        Text(progress)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                } else {
                    Button(action.title, action: relaunch)
                        .buttonStyle(.borderedProminent)
                        .controlSize(.large)
                        .keyboardShortcut(.defaultAction)
                }
                Button("Show Accessibility Elements Instead", action: showElements)
                    .buttonStyle(.link)
                    .disabled(isRunning)
                    .help("Show the screen’s accessibility elements, cut from a screenshot, instead of the app’s views")
                if case .failed(let message) = actionState {
                    Label(message, systemImage: "exclamationmark.triangle.fill")
                        .symbolRenderingMode(.multicolor)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: 360)
                }
            }
        }
    }

    private var isRunning: Bool {
        if case .running = actionState { true } else { false }
    }
}

/// A slim line above the canvas about what it shows (e.g. accessibility elements standing in for
/// the app's views), with the reason as its help tag, the note's action (Relaunch to Inspect)
/// with its progress or failure, and a button that hides it.
struct SnapshotNoteBar: View {
    let note: ViewSnapshotNote
    var actionState: ViewInspectorModel.ActionState = .idle
    var perform: (ViewSnapshotAction) -> Void = { _ in }
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "info.circle")
                .foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 2) {
                Text(note.text)
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
                    .fixedSize(horizontal: false, vertical: true)
                if case .failed(let message) = actionState {
                    Label(message, systemImage: "exclamationmark.triangle.fill")
                        .symbolRenderingMode(.multicolor)
                        .lineLimit(4)
                        .fixedSize(horizontal: false, vertical: true)
                }
                // Under the text, so the text keeps the bar's width at the narrowest canvas.
                if let action = note.action {
                    HStack(spacing: 6) {
                        if case .running(let progress) = actionState {
                            ProgressView()
                                .controlSize(.small)
                            Text(progress)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        } else {
                            Button(action.title) { perform(action) }
                                .controlSize(.small)
                                .help(note.detail ?? action.title)
                        }
                    }
                    .padding(.top, 2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: dismiss) {
                Label("Hide Note", systemImage: "xmark")
                    .labelStyle(.iconOnly)
            }
            .buttonStyle(.borderless)
            .controlSize(.small)
            .help("Hide this note")
        }
        .font(.callout)
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .frame(minWidth: 0, maxWidth: .infinity)
        .background(.bar)
        .help(note.detail ?? note.text)
    }
}

/// The selected view's ancestors, root first, each a button that selects it; and, while the
/// canvas is narrowed to one view, a button back to all views.
private struct PathBar: View {
    let model: ViewInspectorModel

    var body: some View {
        HStack(spacing: 8) {
            if let focused = model.focusedNode {
                Button {
                    model.focus(on: nil)
                } label: {
                    Label("All Views", systemImage: "chevron.backward")
                }
                .controlSize(.small)
                .help("Show every view again (now showing \(focused.className) and what is inside it)")
                Divider().frame(height: 14)
            }
            // The whole path when it fits; otherwise its end, where the selected view is, with
            // the outermost views fading out at the leading edge.
            ViewThatFits(in: .horizontal) {
                path
                    .frame(maxWidth: .infinity, alignment: .leading)
                path
                    .frame(minWidth: 0, maxWidth: .infinity, alignment: .trailing)
                    .clipped()
                    .mask {
                        HStack(spacing: 0) {
                            LinearGradient(colors: [.clear, .black], startPoint: .leading, endPoint: .trailing)
                                .frame(width: 24)
                            Color.black
                        }
                    }
            }
            .frame(minWidth: 0, maxWidth: .infinity)
        }
        .padding(.horizontal, 10)
        .frame(height: 28)
        .background(.bar)
    }
}

extension PathBar {
    fileprivate var path: some View {
        HStack(spacing: 2) {
            let path = model.selectionPath
            if path.isEmpty {
                Text("No Selection")
                    .foregroundStyle(.secondary)
            }
            ForEach(Array(path.enumerated()), id: \.element.id) { index, node in
                if index > 0 {
                    Image(systemName: "chevron.compact.right")
                        .foregroundStyle(.tertiary)
                }
                Button {
                    model.select(node.id)
                } label: {
                    Label(node.className, systemImage: node.kind.systemImage)
                        .labelStyle(PathLabelStyle(isLast: index == path.count - 1))
                }
                .buttonStyle(.plain)
                .help("Select \(node.className)")
            }
        }
        .font(.callout)
        .fixedSize(horizontal: true, vertical: false)
    }
}

private struct PathLabelStyle: LabelStyle {
    let isLast: Bool

    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 3) {
            configuration.icon
                .foregroundStyle(.secondary)
                .imageScale(.small)
            configuration.title
                .foregroundStyle(isLast ? .primary : .secondary)
        }
        .lineLimit(1)
    }
}
