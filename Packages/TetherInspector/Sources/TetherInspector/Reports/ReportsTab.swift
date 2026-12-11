import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// The Reports tab: crashes, spins, the live log and diagnostics.
///
/// Give it a model you keep for the session (`init(model:)`), or let it make one
/// (`init(session:summarizer:)`); with the second form, put `.id(session.device.id)` on the view.
public struct ReportsTab: View {
    @State private var model: ReportsModel

    public init(model: ReportsModel) {
        _model = State(initialValue: model)
    }

    public init(session: any DeviceSession, summarizer: (any ReportSummarizer)? = nil) {
        self.init(model: ReportsModel(session: session, summarizer: summarizer))
    }

    public var body: some View {
        if model.isSupported {
            ReportsContent(model: model)
        } else {
            UnsupportedView(
                title: "Reports Unavailable",
                systemImage: "doc.text.magnifyingglass",
                message: "Tether can’t read crash reports or the log of \(model.session.device.kindPhrase)."
            )
        }
    }
}

private struct ReportsContent: View {
    @Bindable var model: ReportsModel

    var body: some View {
        let sections = model.availableSections
        VStack(spacing: 0) {
            if sections.count > 1 {
                sectionPicker(sections)
                    .padding(.horizontal, 10)
                    .padding(.top, 10)
            }
            if model.section == .logs {
                if model.supportsLogs {
                    LogSection(model: model.logs)
                } else {
                    UnsupportedView(
                        title: "Log Unavailable",
                        systemImage: "text.alignleft",
                        message: "Tether can’t read the log of \(model.session.device.kindPhrase)."
                    )
                }
            } else if !model.supportsReports {
                UnsupportedView(
                    title: "Reports Unavailable",
                    systemImage: "doc.text.magnifyingglass",
                    message: "Tether can’t read diagnostic reports from \(model.session.device.kindPhrase)."
                )
            } else if let report = model.selectedReport {
                ReportDetail(model: model, report: report)
            } else {
                ReportList(model: model, isBelowPicker: sections.count > 1)
            }
        }
        .task {
            if !sections.contains(model.section), let first = sections.first {
                model.section = first
            }
            await model.refresh()
        }
    }

    /// Four equal segments ask for more than the column, so this becomes a pop-up button there,
    /// at the leading edge above the filter field like a title for the list.
    private func sectionPicker(_ sections: [ReportsModel.Section]) -> some View {
        AdaptivePicker("Section", values: sections, selection: $model.section) {
            model.title(for: $0)
        }
    }
}

// MARK: - Report list

private struct ReportList: View {
    @Bindable var model: ReportsModel
    /// The section picker sits above, so the filter row needs less room above it.
    var isBelowPicker = false
    @State private var reportToDelete: DiagnosticReport?
    @State private var highlighted: DiagnosticReport.ID?

    var body: some View {
        VStack(spacing: 0) {
            InspectorFilterField(text: $model.filterText) {
                Button("Refresh", systemImage: "arrow.clockwise") {
                    Task { await model.refresh() }
                }
                .inspectorIconButtons()
                .help("Reload the reports")
                .disabled(model.isLoading)
            }
            .padding(.horizontal, 10)
            .padding(.top, isBelowPicker ? 8 : 10)
            .padding(.bottom, 4)
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            content
        }
        .modifier(DeleteReportConfirmation(model: model, report: $reportToDelete))
    }

    @ViewBuilder
    private var content: some View {
        let reports = model.visibleReports
        if !model.hasLoaded && model.reports.isEmpty {
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if reports.isEmpty {
            let sectionTitle = model.title(for: model.section)
            let emptyNoun = model.isAndroid && model.section == .spins ? "ANR" : sectionTitle.lowercased()
            ContentUnavailableView(
                model.filterText.isEmpty ? "No \(sectionTitle)" : "No Results",
                systemImage: model.filterText.isEmpty ? "checkmark.seal" : "magnifyingglass",
                description: Text(model.filterText.isEmpty
                    ? "\(model.session.device.name) has no \(emptyNoun) reports."
                    : "No report matches “\(model.filterText)”.")
            )
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollView {
                InspectorCard {
                    LazyVStack(spacing: 0) {
                        ForEach(Array(reports.enumerated()), id: \.element.id) { index, report in
                            if index > 0 { RowDivider() }
                            ReportRow(
                                report: report,
                                isSelected: report.id == highlighted,
                                showPreview: { Task { await model.select(report.id) } }
                            )
                            .contentShape(.rect)
                            .onTapGesture(count: 2) {
                                Task { await model.withFile(for: report, Files.open) }
                            }
                            .simultaneousGesture(TapGesture().onEnded { highlighted = report.id })
                            .onDrag { dragProvider(for: report) }
                            .contextMenu {
                                ReportActions(model: model, report: report, reportToDelete: $reportToDelete)
                            }
                            .accessibilityAction(named: "Open") {
                                Task { await model.withFile(for: report, Files.open) }
                            }
                        }
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
            }
        }
    }

    /// Hands Finder, Xcode or Mail a file of the report, fetched from the device when needed.
    private func dragProvider(for report: DiagnosticReport) -> NSItemProvider {
        let provider = NSItemProvider()
        provider.suggestedName = report.name
        let type = UTType(filenameExtension: (report.name as NSString).pathExtension) ?? .data
        let model = model
        provider.registerFileRepresentation(for: type.conforms(to: .data) ? type : .data, visibility: .all) { completion in
            // The item provider's completion handler may be called from any thread.
            nonisolated(unsafe) let completion = completion
            Task { @MainActor in
                do {
                    completion(try await model.fileURL(for: report), false, nil)
                } catch {
                    completion(nil, false, error)
                }
            }
            return nil
        }
        return provider
    }
}

private struct ReportRow: View {
    let report: DiagnosticReport
    let isSelected: Bool
    let showPreview: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: icon)
                .foregroundStyle(.primary)
                .frame(width: 20)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline) {
                    Text(report.processName)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    Text(report.date, format: .relative(presentation: .named, unitsStyle: .abbreviated))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .help(report.date.formatted(date: .abbreviated, time: .standard))
                }
                Text(report.name)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            Button("Preview", systemImage: "chevron.right", action: showPreview)
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .foregroundStyle(.tertiary)
                .help("Show the report here")
        }
        .frame(minHeight: 44)
        .padding(.horizontal, 6)
        .background(isSelected ? AnyShapeStyle(.selection) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 6))
        .padding(.horizontal, -6)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private var icon: String {
        switch report.kind {
        case .crash: "exclamationmark.triangle"
        case .hang: "hourglass"
        case .diagnostic: "stethoscope"
        }
    }
}

// MARK: - Report detail

private struct ReportDetail: View {
    @Bindable var model: ReportsModel
    let report: DiagnosticReport
    @State private var reportToDelete: DiagnosticReport?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                Button {
                    model.clearSelection()
                } label: {
                    Label(model.title(for: model.section), systemImage: "chevron.left")
                }
                .buttonStyle(.borderless)
                .help("Back to the list")
                Spacer()
                ControlGroup {
                    ReportActions(model: model, report: report, reportToDelete: $reportToDelete, iconsOnly: true)
                }
                .fixedSize()
            }
            .controlSize(.small)
            .padding(.horizontal, 10)
            .padding(.bottom, 8)
            Divider()
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(report.processName)
                    .font(.headline)
                    .lineLimit(1)
                Text(report.name)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                Text(report.date.formatted(date: .abbreviated, time: .standard))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            if let summary = model.selectedSummary {
                Text(summary)
                    .font(.callout)
                    .textSelection(.enabled)
                    .lineLimit(1...6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(8)
                    .background(.quaternary.opacity(0.6), in: .rect(cornerRadius: 6))
                    .padding(.horizontal, 10)
                    .padding(.bottom, 8)
                    .accessibilityLabel("Summary: \(summary)")
            }
            Divider()
            if let text = model.selectedText {
                ReadOnlyTextView(text: text)
            } else if model.isReadingReport {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ContentUnavailableView("Couldn’t Read Report", systemImage: "doc.questionmark")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .modifier(DeleteReportConfirmation(model: model, report: $reportToDelete))
    }
}

/// Open, Show in Finder, Save As…, Copy and Delete for one report, as menu items or icon buttons.
private struct ReportActions: View {
    let model: ReportsModel
    let report: DiagnosticReport
    @Binding var reportToDelete: DiagnosticReport?
    var iconsOnly = false

    var body: some View {
        Button("Open", systemImage: "arrow.up.forward.app") {
            Task { await model.withFile(for: report, Files.open) }
        }
        .help("Open in the default app")
        Button("Show in Finder", systemImage: "folder") {
            Task { await model.withFile(for: report, Files.showInFinder) }
        }
        .help("Show in Finder")
        if iconsOnly {
            Menu("More", systemImage: "ellipsis") { secondary }
                .menuIndicator(.hidden)
                .help("More actions")
        } else {
            secondary
        }
    }

    @ViewBuilder
    private var secondary: some View {
        Button("Save As…", systemImage: "square.and.arrow.down") { saveAs() }
        if iconsOnly {
            copyButton
        }
        Divider()
        Button("Delete from Device…", systemImage: "trash", role: .destructive) { reportToDelete = report }
    }

    private var copyButton: some View {
        Button("Copy", systemImage: "doc.on.doc") {
            Task {
                do {
                    Pasteboard.copy(try await model.text(of: report))
                } catch {
                    model.errorMessage = describe(error)
                }
            }
        }
    }

    private func saveAs() {
        guard let url = Files.chooseSaveLocation(suggestedName: report.name) else { return }
        Task {
            do {
                try await model.save(report, to: url)
            } catch {
                model.errorMessage = describe(error)
            }
        }
    }
}

private struct DeleteReportConfirmation: ViewModifier {
    let model: ReportsModel
    @Binding var report: DiagnosticReport?

    func body(content: Content) -> some View {
        content.confirmationDialog(
            "Delete \(report?.name ?? "Report")?",
            isPresented: Binding(get: { report != nil }, set: { if !$0 { report = nil } }),
            presenting: report
        ) { report in
            Button("Delete", role: .destructive) {
                Task { await model.delete(report) }
            }
        } message: { _ in
            Text("The report will be removed from \(model.session.device.name). This can’t be undone.")
        }
    }
}
