import AppKit
import SwiftUI
import TetherCore

/// The App Actions tab: send a push notification, open deep links, grant or reset permissions,
/// tidy the status bar, relaunch the app in another language or time zone, reset the keychain.
///
/// Give it a model you keep for the session (`init(model:)`), or let it make one
/// (`init(session:store:)`); with the second form, put `.id(session.device.id)` on the view.
public struct AppActionsTab: View {
    @State private var model: AppActionsModel

    public init(model: AppActionsModel) {
        _model = State(initialValue: model)
    }

    public init(session: any DeviceSession, store: any AppActionsStore) {
        self.init(model: AppActionsModel(session: session, store: store))
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                TargetAppCard(model: model)
                PushCard(model: model)
                DeepLinkCard(model: model)
                PermissionsCard(model: model)
                StatusBarCard(model: model)
                RelaunchCard(model: model)
                CameraCard(model: model)
                KeychainCard(model: model)
            }
            .padding(10)
        }
        .task { await model.refresh() }
    }
}

// MARK: - Pieces the cards share

/// A card with a caption. When `unsupportedReason` is set, it says why in one line and its
/// controls are disabled.
struct ActionCard<Content: View>: View {
    let title: String
    let unsupportedReason: String?
    @ViewBuilder var content: Content

    init(_ title: String, unsupportedReason: String? = nil, @ViewBuilder content: () -> Content) {
        self.title = title
        self.unsupportedReason = unsupportedReason
        self.content = content()
    }

    var body: some View {
        InspectorCard(title) {
            if let unsupportedReason {
                Label(unsupportedReason, systemImage: "info.circle")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 10)
                RowDivider()
            }
            content
                .disabled(unsupportedReason != nil)
        }
    }
}

/// A one-line note under a card's controls, e.g. a payload problem.
struct CardNote: View {
    enum Style { case secondary, problem }
    let text: String
    var style: Style = .secondary

    init(_ text: String, style: Style = .secondary) {
        self.text = text
        self.style = style
    }

    var body: some View {
        Text(text)
            .font(.caption)
            .foregroundStyle(style == .problem ? AnyShapeStyle(.red) : AnyShapeStyle(.secondary))
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .textSelection(.enabled)
    }
}

/// What a card's action is doing: running, done (with a short confirmation) or failed.
struct ActionStatusView: View {
    let model: AppActionsModel
    let action: AppActionsModel.Action
    let runningText: String

    var body: some View {
        Group {
            switch model.status(of: action) {
            case nil:
                EmptyView()
            case .running:
                HStack(spacing: 6) {
                    ProgressView().controlSize(.mini)
                    Text(runningText)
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
                ErrorBanner(message: message) { model.dismissStatus(of: action) }
                    .padding(.horizontal, -10)
                    .padding(.top, -6)
            }
        }
        .onChange(of: model.status(of: action)) { _, status in
            if case .succeeded(let message) = status {
                AccessibilityNotification.Announcement(message).post()
            }
        }
    }
}

/// A popover that asks for a name, for saving a payload or a link.
struct SaveNamePopover: View {
    let title: String
    let prompt: String
    @State var name: String
    let save: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    init(_ title: String, prompt: String, name: String = "", save: @escaping (String) -> Void) {
        self.title = title
        self.prompt = prompt
        _name = State(initialValue: name)
        self.save = save
    }

    private var trimmed: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.headline)
            TextField("Name", text: $name, prompt: Text(prompt))
                .onSubmit(commit)
            Text("A saved one with the same name is replaced.")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Save", action: commit)
                    .keyboardShortcut(.defaultAction)
                    .disabled(trimmed.isEmpty)
            }
        }
        .padding(14)
        .frame(width: 240)
    }

    private func commit() {
        guard !trimmed.isEmpty else { return }
        save(trimmed)
        dismiss()
    }
}

/// An app's icon at row size, or a placeholder glyph.
struct AppIconView: View {
    let app: AppInfo?
    let icon: NSImage?
    var side: CGFloat = 20

    var body: some View {
        if let icon {
            let shape = RoundedRectangle(cornerRadius: side * 0.225, style: .continuous)
            Image(nsImage: icon)
                .resizable()
                .interpolation(.high)
                .scaledToFill()
                .frame(width: side, height: side)
                .clipShape(shape)
                .overlay { shape.strokeBorder(.primary.opacity(0.15), lineWidth: 0.5) }
                .accessibilityHidden(true)
        } else {
            Image(systemName: app?.isSystemApp == true ? "gearshape" : "app")
                .font(.title3)
                .frame(width: side)
                .accessibilityHidden(true)
        }
    }
}

// MARK: - Target app

private struct TargetAppCard: View {
    let model: AppActionsModel

    var body: some View {
        ActionCard("Target App", unsupportedReason: model.canListApps ? nil
            : "Tether can’t list the apps on \(model.session.device.kindPhrase).")
        {
            Menu {
                if !model.developerApps.isEmpty {
                    Section("Developer Apps") { items(model.developerApps) }
                }
                if !model.otherApps.isEmpty {
                    Section("Other Apps") { items(model.otherApps) }
                }
            } label: {
                label
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .disabled(model.apps.isEmpty)
            .accessibilityLabel("Target App")
            .accessibilityValue(model.targetApp.map { "\($0.name), \($0.bundleID)" } ?? "None")
            .accessibilityHint("Push notifications, permissions and relaunch act on this app.")
            if let error = model.appsError {
                ErrorBanner(message: error) {}
                    .padding(.horizontal, -10)
                    .padding(.top, -6)
            }
        }
    }

    private var label: some View {
        HStack(spacing: 8) {
            AppIconView(app: model.targetApp, icon: model.targetApp.flatMap { model.icons[$0.bundleID] }, side: 28)
            VStack(alignment: .leading, spacing: 1) {
                if let app = model.targetApp {
                    Text(app.name)
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Text(app.bundleID)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                } else {
                    Text(model.hasLoaded ? "Choose an App" : "Loading Apps…")
                        .foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 4)
            Image(systemName: "chevron.up.chevron.down")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(.secondary)
                .frame(width: 16, height: 20)
                .background(.fill.tertiary, in: .rect(cornerRadius: 5))
        }
        .frame(minHeight: 48)
        .contentShape(.rect)
    }

    @ViewBuilder
    private func items(_ apps: [AppInfo]) -> some View {
        ForEach(apps) { app in
            Toggle(isOn: Binding(
                get: { model.targetBundleID == app.bundleID },
                set: { if $0 { model.selectTarget(app.bundleID) } }
            )) {
                if let icon = model.icons[app.bundleID] {
                    Label { Text(menuTitle(app)) } icon: { Image(nsImage: Self.menuIcon(icon)) }
                } else {
                    Text(menuTitle(app))
                }
            }
        }
    }

    private func menuTitle(_ app: AppInfo) -> String { "\(app.name) — \(app.bundleID)" }

    /// The icon scaled to a menu item's size; menus draw images at their own size.
    private static func menuIcon(_ image: NSImage) -> NSImage {
        let side: CGFloat = 16
        let resized = NSImage(size: NSSize(width: side, height: side), flipped: false) { rect in
            NSBezierPath(roundedRect: rect, xRadius: side * 0.225, yRadius: side * 0.225).addClip()
            image.draw(in: rect)
            return true
        }
        return resized
    }
}
