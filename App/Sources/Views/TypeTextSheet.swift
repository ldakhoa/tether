import SwiftUI
import TetherTheme
import TetherCore

/// Types a block of text on the device, for text that is awkward to type key by key.
struct TypeTextSheet: View {
    let mirror: MirrorModel
    @Environment(\.dismiss) private var dismiss
    @State private var text = ""
    @State private var error: String?
    @State private var isSending = false
    @FocusState private var isFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Type Text on \(mirror.device.name)")
                .font(.headline)
            Text("Tether types this into whatever has keyboard focus on the device.")
                .font(.callout)
                .foregroundStyle(.theme.secondaryText)
            TextEditor(text: $text)
                .font(.body.monospaced())
                .scrollContentBackground(.hidden)
                .padding(6)
                .background(.theme.elevatedBackground, in: .rect(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                .frame(minHeight: 120)
                .focused($isFocused)
                .accessibilityLabel("Text to type")
            if let error {
                Label(error, systemImage: "exclamationmark.triangle.fill")
                    .font(.callout)
                    .foregroundStyle(.theme.error)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Button("Paste from Mac") {
                    if let pasted = NSPasteboard.general.string(forType: .string) { text = pasted }
                }
                .disabled(isSending)
                Spacer()
                if isSending { ProgressView().controlSize(.small) }
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Type") { send() }
                    .keyboardShortcut(.return, modifiers: .command)
                    .buttonStyle(.borderedProminent)
                    .tint(ThemeStyle(.accent))
                    .disabled(text.isEmpty || isSending)
            }
        }
        .padding(20)
        .frame(width: 420)
        .onAppear { isFocused = true }
        .onChange(of: text) { error = nil }
    }

    private func send() {
        isSending = true
        error = nil
        Task {
            if let failure = await mirror.typeText(text) {
                error = failure
            } else {
                dismiss()
            }
            isSending = false
        }
    }
}
