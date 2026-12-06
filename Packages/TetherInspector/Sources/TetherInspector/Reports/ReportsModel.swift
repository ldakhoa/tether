import Foundation
import Observation
import TetherCore

/// Turns a raw report into a short explanation shown above it, e.g. the exception and the
/// faulting frame of a crash. Return nil when there is nothing useful to say.
public protocol ReportSummarizer: Sendable {
    func summary(of report: Data) -> String?
}

/// State and actions behind the Reports tab: the device's diagnostic reports and its log.
@Observable @MainActor
public final class ReportsModel {
    public enum Section: String, CaseIterable, Identifiable, Sendable {
        case crashes
        /// Reports of an app that stopped responding.
        case spins
        case logs
        case diagnostics

        public var id: String { rawValue }

        public var title: String {
            switch self {
            case .crashes: "Crashes"
            case .spins: "Spins"
            case .diagnostics: "Diagnostics"
            case .logs: "Logs"
            }
        }

        /// Platform-idiomatic section name: Android uses "ANRs" for hangs and "Logcat" for logs.
        public func title(for platform: DevicePlatform) -> String {
            guard platform == .android else { return title }
            return switch self {
            case .crashes: "Crashes"
            case .spins: "ANRs"
            case .logs: "Logcat"
            case .diagnostics: "Diagnostics"
            }
        }

        /// The report kind this section lists; nil for Logs.
        public var reportKind: DiagnosticReport.Kind? {
            switch self {
            case .crashes: .crash
            case .spins: .hang
            case .diagnostics: .diagnostic
            case .logs: nil
            }
        }
    }

    public let session: any DeviceSession
    public let summarizer: (any ReportSummarizer)?
    /// The live log, shown in the Logs section.
    public let logs: LogStreamModel

    public var section: Section = .crashes
    /// Text a report's name, process or bundle identifier must contain.
    public var filterText = ""
    /// Every report on the device, newest first.
    public private(set) var reports: [DiagnosticReport] = []
    public private(set) var isLoading = false
    public private(set) var hasLoaded = false
    public var errorMessage: String?

    public private(set) var selectedReportID: DiagnosticReport.ID?
    /// The selected report's contents, once read.
    public private(set) var selectedContents: Data?
    public private(set) var selectedSummary: String?
    public private(set) var isReadingReport = false

    private let temporaryDirectory: URL

    public init(
        session: any DeviceSession,
        summarizer: (any ReportSummarizer)? = nil,
        logs: LogStreamModel? = nil,
        temporaryDirectory: URL? = nil
    ) {
        self.session = session
        self.summarizer = summarizer
        self.logs = logs ?? LogStreamModel(session: session)
        self.temporaryDirectory = temporaryDirectory
            ?? FileManager.default.temporaryDirectory.appending(path: "TetherReports", directoryHint: .isDirectory)
    }

    public var isAndroid: Bool { session.device.platform == .android }
    public var supportsReports: Bool { session.capabilities.contains(.diagnosticReports) }
    public var supportsLogs: Bool { session.capabilities.contains(.logs) }
    public var isSupported: Bool { supportsReports || supportsLogs }

    /// Sections available on this device; unavailable sections are omitted.
    public var availableSections: [Section] {
        Section.allCases.filter { $0 == .logs ? supportsLogs : supportsReports }
    }

    public func title(for section: Section) -> String {
        section.title(for: session.device.platform)
    }

    /// The reports of the current section that match the filter, newest first.
    public var visibleReports: [DiagnosticReport] {
        guard let kind = section.reportKind else { return [] }
        let query = filterText.trimmingCharacters(in: .whitespacesAndNewlines)
        return reports.filter { report in
            guard report.kind == kind else { return false }
            guard !query.isEmpty else { return true }
            return report.name.localizedStandardContains(query)
                || report.processName.localizedStandardContains(query)
                || (report.bundleID?.localizedStandardContains(query) ?? false)
        }
    }

    public var selectedReport: DiagnosticReport? {
        selectedReportID.flatMap { id in reports.first { $0.id == id } }
    }

    /// The selected report as text.
    public var selectedText: String? {
        selectedContents.map { String(decoding: $0, as: UTF8.self) }
    }

    // MARK: Loading

    public func refresh() async {
        guard supportsReports else { return }
        isLoading = true
        defer {
            isLoading = false
            hasLoaded = true
        }
        do {
            reports = try await session.diagnosticReports().sorted { $0.date > $1.date }
            if let id = selectedReportID, !reports.contains(where: { $0.id == id }) {
                clearSelection()
            }
        } catch is CancellationError {
        } catch {
            errorMessage = describe(error)
        }
    }

    /// Selects a report and reads its contents. Nil clears the selection.
    public func select(_ id: DiagnosticReport.ID?) async {
        if id == selectedReportID, id == nil || selectedContents != nil || isReadingReport { return }
        clearSelection()
        selectedReportID = id
        guard let id else { return }
        isReadingReport = true
        defer { if selectedReportID == id { isReadingReport = false } }
        do {
            let data = try await session.readDiagnosticReport(id)
            guard selectedReportID == id else { return }
            selectedContents = data
            selectedSummary = summarizer?.summary(of: data)
        } catch is CancellationError {
        } catch {
            guard selectedReportID == id else { return }
            errorMessage = describe(error)
        }
    }

    public func clearSelection() {
        selectedReportID = nil
        selectedContents = nil
        selectedSummary = nil
        isReadingReport = false
    }

    // MARK: Actions

    /// Deletes the report from the device and reloads the list.
    public func delete(_ report: DiagnosticReport) async {
        do {
            try await session.deleteDiagnosticReport(report.id)
            if selectedReportID == report.id { clearSelection() }
        } catch {
            errorMessage = describe(error)
        }
        await refresh()
    }

    /// A file on this Mac with the report in it: its `localURL` when it has one, otherwise a
    /// copy written to a temporary folder.
    public func fileURL(for report: DiagnosticReport) async throws -> URL {
        if let local = report.localURL, FileManager.default.fileExists(atPath: local.path(percentEncoded: false)) {
            return local
        }
        let data = try await contents(of: report)
        try FileManager.default.createDirectory(at: temporaryDirectory, withIntermediateDirectories: true)
        let url = temporaryDirectory.appending(path: Self.safeFileName(report.name))
        try data.write(to: url, options: .atomic)
        return url
    }

    /// Writes the report to `url`.
    public func save(_ report: DiagnosticReport, to url: URL) async throws {
        try await contents(of: report).write(to: url, options: .atomic)
    }

    /// The report's text, for the pasteboard.
    public func text(of report: DiagnosticReport) async throws -> String {
        String(decoding: try await contents(of: report), as: UTF8.self)
    }

    /// Runs `action` with a file for the report, reporting a failure in `errorMessage`.
    public func withFile(for report: DiagnosticReport, _ action: (URL) -> Void) async {
        do {
            action(try await fileURL(for: report))
        } catch {
            errorMessage = describe(error)
        }
    }

    private func contents(of report: DiagnosticReport) async throws -> Data {
        if report.id == selectedReportID, let selectedContents { return selectedContents }
        return try await session.readDiagnosticReport(report.id)
    }

    static func safeFileName(_ name: String) -> String {
        let cleaned = name.replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
        return cleaned.isEmpty ? "report.txt" : cleaned
    }
}
