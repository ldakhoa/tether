import AppKit
import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// The JSON editor, file chooser, saved payloads and Send.
struct PushCard: View {
    @Bindable var model: AppActionsModel
    @State private var isChoosingFile = false
    @State private var isSaving = false
    @State private var isDropTargeted = false
    @State private var appForNotifications: AppInfo?

    static let payloadTypes: [UTType] = [.json, Files.type(forExtension: "apns", conformingTo: .json)]

    var body: some View {
        ActionCard("Push Notification", unsupportedReason: model.unsupportedReason(for: .push)) {
            VStack(alignment: .leading, spacing: 8) {
                PayloadEditor(text: $model.payloadText)
                    .frame(height: 168)
                    .background(.background.opacity(0.6), in: .rect(cornerRadius: 6))
                    .overlay {
                        RoundedRectangle(cornerRadius: 6)
                            .strokeBorder(borderColor, lineWidth: isDropTargeted ? 2 : 0.5)
                    }
                if let problem = model.payloadProblem {
                    CardNote(problem.localizedDescription, style: .problem)
                } else if model.targetApp == nil {
                    CardNote("Choose the app to send it to above.")
                }
                buttons
            }
            .padding(.vertical, 10)
            ActionStatusView(model: model, action: .push, runningText: "Sending…")
            if model.session.simulatorUtilities != nil {
                RowDivider()
                InspectorRow("Delivered", systemImage: "bell") {
                    Button("View…") { appForNotifications = model.targetApp }
                        .controlSize(.small)
                        .disabled(model.targetApp == nil)
                        .accessibilityLabel("View Delivered Notifications")
                }
            }
        }
        .sheet(item: $appForNotifications) { app in
            SimulatorLibrarySheet(session: model.session, library: .notifications(app))
        }
        .dropDestination(for: URL.self) { urls, _ in
            guard let url = urls.first(where: { AppActionsModel.payloadExtensions.contains($0.pathExtension.lowercased()) })
            else { return false }
            model.openPayloadFile(at: url)
            return true
        } isTargeted: { isDropTargeted = $0 && model.supports(.pushNotifications) }
        .fileImporter(isPresented: $isChoosingFile, allowedContentTypes: Self.payloadTypes) { result in
            if case .success(let url) = result { model.openPayloadFile(at: url) }
        }
        .fileDialogMessage("Choose a .json or .apns payload file.")
    }

    private var borderColor: Color {
        if isDropTargeted { return .accentColor }
        return model.payloadProblem == nil ? Color.primary.opacity(0.15) : Color.red.opacity(0.7)
    }

    private var buttons: some View {
        HStack(spacing: 6) {
            Button("Open…") { isChoosingFile = true }
                .help("Open a .json or .apns payload file. You can also drop one on this card.")
            Menu("Saved") {
                if model.savedPayloads.isEmpty {
                    Text("No Saved Payloads")
                }
                ForEach(model.savedPayloads) { payload in
                    Button(payload.name) { model.loadPayload(payload) }
                }
                Divider()
                Button("Save Payload…") { isSaving = true }
                if !model.savedPayloads.isEmpty {
                    Menu("Delete") {
                        ForEach(model.savedPayloads) { payload in
                            Button(payload.name, role: .destructive) { model.deletePayload(payload) }
                        }
                    }
                }
            }
            .fixedSize()
            .help("Load, save or delete saved payloads")
            .popover(isPresented: $isSaving, arrowEdge: .bottom) {
                SaveNamePopover("Save Payload", prompt: "New message") { model.savePayload(named: $0) }
            }
            Spacer(minLength: 0)
            Button("Send") { Task { await model.sendPush() } }
                .buttonStyle(.borderedProminent)
                .disabled(!model.canSendPush)
                .help(model.targetApp.map { "Send the payload to \($0.name)" } ?? "Choose an app first")
        }
        .controlSize(.small)
    }
}

/// A plain-text, monospaced editor for JSON: no smart quotes, dashes or spelling fixes, which
/// would make the payload invalid.
struct PayloadEditor: NSViewRepresentable {
    @Binding var text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSTextView.scrollableTextView()
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder
        if let textView = scrollView.documentView as? NSTextView {
            textView.isEditable = true
            textView.isRichText = false
            textView.allowsUndo = true
            textView.drawsBackground = false
            textView.font = .monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
            textView.textColor = .labelColor
            textView.textContainerInset = NSSize(width: 4, height: 6)
            textView.isAutomaticQuoteSubstitutionEnabled = false
            textView.isAutomaticDashSubstitutionEnabled = false
            textView.isAutomaticTextReplacementEnabled = false
            textView.isAutomaticSpellingCorrectionEnabled = false
            textView.isContinuousSpellCheckingEnabled = false
            textView.isGrammarCheckingEnabled = false
            textView.isAutomaticLinkDetectionEnabled = false
            textView.smartInsertDeleteEnabled = false
            textView.setAccessibilityLabel("Payload JSON")
            textView.delegate = context.coordinator
            textView.string = text
        }
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        context.coordinator.text = $text
        guard let textView = scrollView.documentView as? NSTextView else { return }
        if textView.string != text {
            textView.string = text
        }
        textView.isEditable = context.environment.isEnabled
        textView.textColor = context.environment.isEnabled ? .labelColor : .tertiaryLabelColor
    }

    func makeCoordinator() -> Coordinator { Coordinator(text: $text) }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var text: Binding<String>

        init(text: Binding<String>) { self.text = text }

        func textDidChange(_ notification: Notification) {
            guard let textView = notification.object as? NSTextView else { return }
            text.wrappedValue = textView.string
        }

        /// Tab moves the focus on, as in other fields, so the editor doesn't trap the keyboard.
        func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            if selector == #selector(NSResponder.insertTab(_:)) {
                textView.window?.selectNextKeyView(nil)
                return true
            }
            if selector == #selector(NSResponder.insertBacktab(_:)) {
                textView.window?.selectPreviousKeyView(nil)
                return true
            }
            return false
        }
    }
}
