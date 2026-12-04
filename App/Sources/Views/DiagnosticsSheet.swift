import AppKit
import SwiftUI
import TetherDiagnostics

/// Help ▸ Export Diagnostics… and Report a Bug…
struct HelpCommands: Commands {
    let model: AppModel
    /// The bug report page; nil leaves Report a Bug… out of the menu.
    var reportPage: URL? = BugReport.liveURL
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        CommandGroup(after: .help) {
            Divider()
            Button("Export Diagnostics…") {
                model.showMainWindow(openWindow)
                model.exportDiagnostics()
            }
            if let reportPage {
                Button("Report a Bug…") {
                    model.showMainWindow(openWindow)
                    model.exportDiagnostics(reportingTo: reportPage)
                }
            }
        }
    }
}

/// Collects diagnostics, shows what the file will hold, and saves it where the person chooses.
struct DiagnosticsSheet: View {
    let export: DiagnosticsExportModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 6) {
                Text(export.issuePage == nil ? "Export Diagnostics" : "Report a Bug")
                    .font(.headline)
                Text(
                    "Tether collects its settings, logs and crash reports and what it knows about this Mac, its developer tools and devices into one file. Names, your user name, your home folder, serial numbers and device identifiers are removed before anything is saved, and nothing is sent anywhere."
                )
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                if export.issuePage != nil {
                    Text("After you save, Tether shows the file in Finder and opens the bug report page in your browser. Attach the file there and send the report yourself; Tether sends nothing.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(20)

            Divider()

            Group {
                if let report = export.report {
                    contents(report)
                } else {
                    VStack(spacing: 10) {
                        ProgressView()
                        Text("Collecting…")
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(minHeight: 300)

            Divider()

            HStack {
                if let message = export.errorMessage {
                    Label(message, systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.red)
                        .font(.callout)
                        .lineLimit(2)
                } else if case .saving = export.phase {
                    ProgressView().controlSize(.small)
                    Text("Saving…").foregroundStyle(.secondary)
                }
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(export.issuePage == nil ? "Save…" : "Save and Report…") { save() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(export.report == nil || export.isBusy)
            }
            .padding(20)
        }
        .frame(width: 560, height: 520)
        .task { await export.collect() }
    }

    private func contents(_ report: DiagnosticsReport) -> some View {
        List {
            Section {
                ForEach(report.overview, id: \.path) { file in
                    FileRow(name: file.path, bytes: file.size)
                }
            } header: {
                Text("Overview")
            } footer: {
                Text("What each file is and what was removed.")
            }
            ForEach(report.sections, id: \.id) { section in
                Section {
                    ForEach(section.files, id: \.path) { file in
                        FileRow(name: file.path, bytes: file.size)
                    }
                } header: {
                    HStack {
                        Text(section.title)
                        Spacer()
                        Text(Self.statusText(section.status))
                            .foregroundStyle(section.status == .failed ? AnyShapeStyle(.red) : AnyShapeStyle(.secondary))
                    }
                } footer: {
                    Text(section.summary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .help(section.summary)
                }
            }
        }
        .listStyle(.inset)
    }

    private static func statusText(_ status: SectionStatus) -> String {
        switch status {
        case .ok: "Collected"
        case .problems: "Partly collected"
        case .failed: "Failed"
        case .skipped: "Not collected"
        }
    }

    private func save() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.zip]
        panel.nameFieldStringValue = DiagnosticsSetup.defaultFileName(for: Date())
        panel.canCreateDirectories = true
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task {
            if let saved = await export.save(to: url) {
                NSWorkspace.shared.activateFileViewerSelecting([saved])
                if let page = export.issuePage { NSWorkspace.shared.open(page) }
                dismiss()
            }
        }
    }
}

private struct FileRow: View {
    let name: String
    let bytes: Int

    var body: some View {
        LabeledContent {
            Text(DiagnosticsExportModel.sizeText(bytes))
                .monospacedDigit()
        } label: {
            Label(name, systemImage: "doc.text")
        }
    }
}
