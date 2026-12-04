public import SwiftUI
import TetherWebInspector

/// The Web Views window: the device's inspectable pages by app, each with Inspect (or Show once
/// its Web Inspector window is open).
public struct WebViewsView: View {
    @Bindable var model: WebViewsModel

    public init(model: WebViewsModel) {
        self.model = model
    }

    public var body: some View {
        content
            .frame(minWidth: 420, idealWidth: 520, minHeight: 280, idealHeight: 420)
            .alert(
                "The Web Inspector Could Not Open",
                isPresented: Binding(get: { model.inspectError != nil }, set: { if !$0 { model.inspectError = nil } })
            ) {
                Button("OK") { model.inspectError = nil }
            } message: {
                Text(model.inspectError ?? "")
            }
    }

    @ViewBuilder private var content: some View {
        switch model.content {
        case .loading:
            ProgressView()
                .controlSize(.small)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .list(let groups):
            List {
                ForEach(groups) { group in
                    Section(group.name) {
                        ForEach(group.pages) { page in
                            WebViewRow(page: page, model: model)
                        }
                    }
                }
            }
        case .empty(let message):
            ContentUnavailableView("No Web Views", systemImage: "safari", description: Text(message))
        case .notRunning:
            ContentUnavailableView(
                "Simulator Not Running", systemImage: "iphone.slash",
                description: Text("Start \(model.deviceName) to inspect its web views."))
        case .unavailable(let reason):
            ContentUnavailableView {
                Label("Web Inspector Not Responding", systemImage: "exclamationmark.triangle")
            } description: {
                Text(reason)
            } actions: {
                Button("Try Again") { Task { await model.refresh() } }
            }
        }
    }
}

private struct WebViewRow: View {
    let page: WebInspectorPage
    let model: WebViewsModel

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(page.title.isEmpty ? "Untitled" : page.title)
                    .lineLimit(1)
                Text(page.url)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if model.isHeldElsewhere(page) {
                    Text("Another inspector is attached")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 8)
            Button(model.buttonTitle(for: page)) {
                Task { await model.choose(page) }
            }
        }
        .padding(.vertical, 2)
    }
}
