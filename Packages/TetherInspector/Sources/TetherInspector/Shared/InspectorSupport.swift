import AppKit
import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// The tabs this package provides, with the title and symbol an inspector picker shows.
public enum TetherInspectorTab: String, CaseIterable, Identifiable, Sendable {
    case settings
    case apps
    case reports
    case build
    case network
    case actions

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .apps: "Apps"
        case .reports: "Reports"
        case .build: "Build & Run"
        case .network: "Network"
        case .actions: "App Actions"
        case .settings: "Device Settings"
        }
    }

    public var systemImage: String {
        switch self {
        case .apps: "square.grid.2x2"
        case .reports: "doc.text.magnifyingglass"
        case .build: "hammer"
        case .network: "network"
        case .actions: "bolt"
        case .settings: "slider.horizontal.3"
        }
    }
}

/// A short, readable message for any error a session or service throws.
func describe(_ error: any Error) -> String {
    if let localized = error as? LocalizedError, let description = localized.errorDescription {
        return description
    }
    return error.localizedDescription
}

enum Pasteboard {
    @MainActor
    static func copy(_ string: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(string, forType: .string)
    }
}

enum Files {
    @MainActor
    static func open(_ url: URL) {
        NSWorkspace.shared.open(url)
    }

    @MainActor
    static func showInFinder(_ url: URL) {
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    /// Asks where to save a file. Nil when the person cancels.
    @MainActor
    static func chooseSaveLocation(suggestedName: String) -> URL? {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = suggestedName
        panel.canCreateDirectories = true
        return panel.runModal() == .OK ? panel.url : nil
    }

    /// The content type for a file extension, falling back to plain data.
    static func type(forExtension ext: String, conformingTo base: UTType = .data) -> UTType {
        UTType(filenameExtension: ext, conformingTo: base) ?? base
    }
}

/// An error message under the tab's controls, dismissed with its close button.
struct ErrorBanner: View {
    let message: String
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
                .accessibilityHidden(true)
            Text(message)
                .font(.callout)
                .lineLimit(1...5)
                .help(message)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("Dismiss", systemImage: "xmark", action: dismiss)
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .controlSize(.small)
        }
        .padding(8)
        .background(.orange.opacity(0.12), in: .rect(cornerRadius: 6))
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
    }
}

/// The explanation shown when the device cannot do what a tab is for.
struct UnsupportedView: View {
    let title: String
    let systemImage: String
    let message: String

    var body: some View {
        ContentUnavailableView(title, systemImage: systemImage, description: Text(message))
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

extension DeviceDescriptor {
    /// "this simulator", "this device": for sentences in empty states.
    var kindPhrase: String {
        switch kind {
        case .simulator: "this simulator"
        case .emulator: "this emulator"
        case .physical: "this device"
        }
    }
}
