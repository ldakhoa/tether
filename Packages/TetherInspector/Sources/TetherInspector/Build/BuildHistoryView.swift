import AppKit
import Charts
import SwiftUI
import TetherCore

/// How long Xcode builds on this Mac took: every build from Xcode, `xcodebuild` and Build & Run,
/// with totals, the clean and incremental split, a chart and the recent builds. Needs no device.
///
/// Give it a model you keep (`init(model:)`), or let it make one (`init(service:)`).
public struct BuildHistoryView: View {
    @State private var model: BuildHistoryModel
    /// False when the view sits inside the Build tab's own scroll view.
    private let scrolls: Bool

    public init(model: BuildHistoryModel, scrolls: Bool = true) {
        _model = State(initialValue: model)
        self.scrolls = scrolls
    }

    public init(service: any BuildHistoryService, scrolls: Bool = true) {
        self.init(model: BuildHistoryModel(service: service), scrolls: scrolls)
    }

    public var body: some View {
        Group {
            if scrolls {
                ScrollView {
                    BuildHistoryContent(model: model).padding(10)
                }
                .tint(.orange)
            } else {
                BuildHistoryContent(model: model)
            }
        }
        .task { await model.run() }
    }
}

private struct BuildHistoryContent: View {
    @Bindable var model: BuildHistoryModel
    /// How many of the recent builds to list before "Show More".
    @State private var shownBuilds = 10

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header
            InspectorCard {
                InspectorRow("Scheme", systemImage: "list.bullet.rectangle") {
                    InspectorPopUp("Scheme", selection: $model.scheme, valueTitle: model.scheme ?? "All Schemes") {
                        Text("All Schemes").tag(String?.none)
                        if !model.schemes.isEmpty {
                            Divider()
                            ForEach(model.schemes, id: \.self) { Text($0).tag(String?.some($0)) }
                        }
                    }
                }
            }
            if let error = model.error {
                Label(error, systemImage: "exclamationmark.triangle.fill")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .symbolRenderingMode(.multicolor)
                    .lineLimit(1...4)
                    .padding(.horizontal, 4)
            }
            if model.report.summary.all.count == 0 {
                emptyState
            } else {
                summaryCard
                chartCard
                if model.scheme == nil && model.report.schemes.count > 1 {
                    schemesCard
                }
                recentCard
            }
        }
        .onChange(of: model.period) { shownBuilds = 10 }
        .onChange(of: model.scheme) { shownBuilds = 10 }
    }

    /// The title with the period as a pop-up button beside it: four segments would run past the
    /// inspector's column.
    private var header: some View {
        HStack(alignment: .firstTextBaseline) {
            Text("Build History")
                .font(.subheadline.weight(.medium))
                .foregroundStyle(.secondary)
                .padding(.leading, 4)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            Picker("Period", selection: $model.period) {
                ForEach(BuildHistoryModel.Period.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.menu)
            .labelsHidden()
            .controlSize(.small)
            .fixedSize()
        }
    }

    @ViewBuilder
    private var emptyState: some View {
        if !model.isLoading {
            VStack(spacing: 6) {
                Image(systemName: "hammer")
                    .font(.title2)
                    .foregroundStyle(.secondary)
                Text(model.period == .all ? "No Builds Yet" : "No Builds in This Period")
                    .font(.headline)
                Text("Builds from Xcode, xcodebuild and Build & Run appear here a few seconds after they finish.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 24)
            .padding(.horizontal, 8)
        }
    }

    // MARK: Summary

    private var summaryCard: some View {
        let summary = model.report.summary
        return InspectorCard {
            InspectorRow("Builds", systemImage: "hammer") {
                RowValue(summary.all.count.formatted())
            }
            RowDivider()
            InspectorRow("Total Time", systemImage: "clock") {
                RowValue(BuildDurationText.format(summary.all.total))
            }
            RowDivider()
            InspectorRow("Median", systemImage: "chart.bar.xaxis") {
                RowValue(BuildDurationText.format(summary.all.median))
            }
            RowDivider()
            kindRow("Clean", stats: summary.clean, kind: .clean)
            RowDivider()
            kindRow("Incremental", stats: summary.incremental, kind: .incremental)
            if summary.unknown.count > 0 {
                RowDivider()
                kindRow("Unknown", stats: summary.unknown, kind: .unknown)
                    .help("Builds whose log was gone or unreadable when Tether found them.")
            }
            RowDivider()
            InspectorRow("Results", systemImage: "checkmark.circle") {
                RowValue(summary.failed == 0 ? "All succeeded" : "\(summary.failed) failed")
            }
            .help("\(summary.succeeded) succeeded, \(summary.failed) failed")
        }
        .help(Self.kindRule)
    }

    /// The rule behind clean and incremental, shown as help on the summary.
    static let kindRule =
        "A build is clean when Xcode had to create its build folder: a new or cleaned project, or a new configuration or platform. Otherwise it reused earlier work and counts as incremental."

    /// "24 Incremental … median 9.2 s", with the kind's chart colour where other rows have a glyph.
    private func kindRow(_ title: String, stats: BuildDurationStats, kind: BuildHistoryRecord.Kind) -> some View {
        HStack(spacing: 8) {
            Circle()
                .fill(BuildKindStyle.color(kind))
                .frame(width: 8, height: 8)
                .frame(width: 20)
                .accessibilityHidden(true)
            Text("\(stats.count) \(title)").lineLimit(1).layoutPriority(1)
            Spacer(minLength: 8)
            if stats.count > 0 {
                RowValue("median \(BuildDurationText.format(stats.median))")
            }
        }
        .frame(minHeight: 44)
        .accessibilityElement(children: .combine)
    }

    // MARK: Chart

    private var chartCard: some View {
        let builds = model.report.builds
        // Only the kinds on the chart get a legend entry.
        let kinds = BuildHistoryRecord.Kind.allCases.filter { kind in builds.contains { $0.kind == kind } }
        let axis = TimeAxis(period: model.period, builds: builds)
        return InspectorCard("Durations") {
            Chart(builds) { build in
                PointMark(
                    x: .value("Started", build.startedAt),
                    y: .value("Duration", build.duration)
                )
                .foregroundStyle(by: .value("Kind", BuildKindStyle.title(build.kind)))
                // A failed build is a cross, explained in the row help rather than a second legend.
                .symbol(build.outcome == .failed ? BasicChartSymbolShape.cross : .circle)
                .symbolSize(28)
            }
            .chartForegroundStyleScale(domain: kinds.map(BuildKindStyle.title), range: kinds.map(BuildKindStyle.color))
            .chartYAxis {
                AxisMarks(position: .leading, values: .automatic(desiredCount: 4)) { value in
                    AxisGridLine()
                    AxisValueLabel {
                        if let seconds = value.as(Double.self) { Text(BuildDurationText.axis(seconds)) }
                    }
                }
            }
            .chartXScale(domain: axis.domain)
            .chartXAxis {
                AxisMarks(values: axis.ticks) { _ in
                    AxisGridLine()
                    AxisValueLabel(format: axis.format, centered: false)
                }
            }
            .chartLegend(position: .bottom, spacing: 8)
            .font(.caption2)
            .frame(height: 150)
            .padding(.vertical, 10)
            .accessibilityLabel("Build durations over time, by kind")
            if model.report.summary.all.count > builds.count {
                Text("The \(builds.count) most recent of \(model.report.summary.all.count) builds")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .padding(.bottom, 8)
            }
        }
    }

    // MARK: Schemes

    private var schemesCard: some View {
        InspectorCard("By Scheme: Builds · Median") {
            ForEach(Array(model.report.schemes.prefix(8).enumerated()), id: \.element.id) { index, scheme in
                if index > 0 { RowDivider() }
                Button {
                    model.scheme = scheme.scheme
                } label: {
                    InspectorRow(scheme.scheme, systemImage: "list.bullet.rectangle") {
                        RowValue(
                            "\(scheme.summary.all.count) · \(BuildDurationText.format(scheme.summary.all.median))"
                        )
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .help(schemeHelp(scheme))
            }
        }
    }

    private func schemeHelp(_ scheme: BuildSchemeSummary) -> String {
        let s = scheme.summary
        var parts = ["\(s.all.count) builds, \(BuildDurationText.format(s.all.total)) in total"]
        if s.clean.count > 0 { parts.append("clean median \(BuildDurationText.format(s.clean.median))") }
        if s.incremental.count > 0 { parts.append("incremental median \(BuildDurationText.format(s.incremental.median))") }
        if s.failed > 0 { parts.append("\(s.failed) failed") }
        let project = scheme.project.map { " (\($0))" } ?? ""
        return "\(scheme.scheme)\(project): " + parts.joined(separator: ", ") + ". Click to show only this scheme."
    }

    // MARK: Recent builds

    private var recentCard: some View {
        let builds = model.report.builds
        return VStack(alignment: .leading, spacing: 6) {
            InspectorCard("Recent Builds") {
                ForEach(Array(builds.prefix(shownBuilds).enumerated()), id: \.element.id) { index, build in
                    if index > 0 { RowDivider() }
                    BuildHistoryRow(build: build)
                }
            }
            if builds.count > shownBuilds {
                Button("Show More") { shownBuilds += 20 }
                    .buttonStyle(.borderless)
                    .font(.caption)
                    .padding(.leading, 4)
            }
        }
    }
}

/// One recent build: result, scheme, kind and time, and the duration at the trailing edge.
/// The menu opens the build's log, which Xcode deletes when its derived data is cleaned.
private struct BuildHistoryRow: View {
    let build: BuildHistoryRecord
    @State private var logExists = true

    var body: some View {
        HStack(spacing: 8) {
            outcomeIcon
                .frame(width: 20)
            VStack(alignment: .leading, spacing: 1) {
                Text(build.scheme)
                    .lineLimit(1)
                    .truncationMode(.middle)
                HStack(spacing: 4) {
                    Circle()
                        .fill(BuildKindStyle.color(build.kind))
                        .frame(width: 6, height: 6)
                    Text(subtitle)
                        .lineLimit(1)
                }
                .font(.caption)
                .foregroundStyle(.secondary)
            }
            .layoutPriority(1)
            Spacer(minLength: 6)
            Text(BuildDurationText.format(build.duration))
                .monospacedDigit()
                .lineLimit(1)
                .fixedSize()
                .foregroundStyle(.secondary)
            Menu {
                menuItems
            } label: {
                Image(systemName: "ellipsis")
                    .frame(width: 16, height: 20)
                    .contentShape(.rect)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
            .foregroundStyle(.secondary)
            .accessibilityLabel("Build Log")
        }
        .frame(minHeight: 44)
        .contentShape(.rect)
        .contextMenu { menuItems }
        .help(help)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(build.scheme), \(subtitle), \(BuildDurationText.format(build.duration))")
        .task(id: build.logURL) {
            let url = build.logURL
            logExists = await Task.detached { FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) }.value
        }
    }

    @ViewBuilder
    private var menuItems: some View {
        Button("Show Log in Finder", systemImage: "folder") { Files.showInFinder(build.logURL) }
            .disabled(!logExists)
        Button("Open Log in Xcode", systemImage: "hammer") { Self.openInXcode(build.logURL) }
            .disabled(!logExists)
        if !logExists {
            Divider()
            Text("Xcode has deleted this build’s log")
        }
    }

    private var subtitle: String {
        var parts = [BuildKindStyle.title(build.kind)]
        if build.action != .build { parts.append(build.action.rawValue.capitalized) }
        parts.append(build.startedAt.formatted(.relative(presentation: .named, unitsStyle: .narrow)))
        return parts.joined(separator: " · ")
    }

    private var help: String {
        var lines = [
            "\(build.scheme)\(build.project.map { " (\($0))" } ?? "")",
            "\(build.startedAt.formatted(date: .abbreviated, time: .shortened)), \(BuildDurationText.format(build.duration))",
        ]
        let result =
            switch build.outcome {
            case .succeeded: build.warnings > 0 ? "Succeeded with \(build.warnings) warnings" : "Succeeded"
            case .failed: build.errors > 0 ? "Failed with \(build.errors) errors" : "Failed"
            case .unknown: "Result unknown"
            }
        lines.append(result)
        lines.append("\(BuildKindStyle.title(build.kind)): \(build.kindReason)")
        let details = [build.platform, build.configuration, build.compileTasks.map { "\($0) compile tasks" }].compactMap(\.self)
        if !details.isEmpty { lines.append(details.joined(separator: ", ")) }
        let source =
            switch build.source {
            case .xcode: "Built in Xcode"
            case .xcodebuild: "Built with xcodebuild"
            case .tether: "Built with Tether’s Build & Run"
            }
        lines.append(source)
        return lines.joined(separator: "\n")
    }

    @ViewBuilder
    private var outcomeIcon: some View {
        switch build.outcome {
        case .succeeded:
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).accessibilityLabel("Succeeded")
        case .failed:
            Image(systemName: "xmark.octagon.fill").foregroundStyle(.red).accessibilityLabel("Failed")
        case .unknown:
            Image(systemName: "questionmark.circle").foregroundStyle(.secondary).accessibilityLabel("Result unknown")
        }
    }

    /// Xcode shows an `.xcactivitylog` as the build's report; other apps can't read it.
    @MainActor
    private static func openInXcode(_ url: URL) {
        let workspace = NSWorkspace.shared
        guard let xcode = workspace.urlForApplication(withBundleIdentifier: "com.apple.dt.Xcode") else {
            Files.open(url)
            return
        }
        workspace.open([url], withApplicationAt: xcode, configuration: NSWorkspace.OpenConfiguration())
    }
}

/// The chart's time axis: the whole period, with a few ticks on whole hours or days.
struct TimeAxis {
    var domain: ClosedRange<Date>
    var ticks: [Date]
    var format: Date.FormatStyle

    init(period: BuildHistoryModel.Period, builds: [BuildHistoryRecord], now: Date = Date(), calendar: Calendar = .current) {
        let earliest = builds.map(\.startedAt).min() ?? now
        let start = period.start(now: now, calendar: calendar) ?? earliest
        let end = max(now, start.addingTimeInterval(60))
        domain = start...end
        let (unit, step): (Calendar.Component, Int)
        switch period {
        case .today:
            (unit, step, format) = (.hour, 6, .dateTime.hour())
        case .week:
            (unit, step, format) = (.day, 2, .dateTime.weekday(.abbreviated))
        case .month:
            (unit, step, format) = (.day, 7, .dateTime.month(.abbreviated).day())
        case .all:
            let days = max(1, Int(end.timeIntervalSince(start) / 86_400))
            (unit, step, format) = (.day, max(1, days / 3), .dateTime.month(.abbreviated).day())
        }
        // Ticks start at the first midnight in the period.
        var tick = calendar.startOfDay(for: start)
        if tick < start { tick = calendar.date(byAdding: .day, value: 1, to: tick) ?? end }
        var ticks: [Date] = []
        while tick <= end && ticks.count < 8 {
            ticks.append(tick)
            guard let next = calendar.date(byAdding: unit, value: step, to: tick) else { break }
            tick = next
        }
        self.ticks = ticks
    }
}

enum BuildKindStyle {
    static func title(_ kind: BuildHistoryRecord.Kind) -> String {
        switch kind {
        case .clean: "Clean"
        case .incremental: "Incremental"
        case .unknown: "Unknown"
        }
    }

    static func color(_ kind: BuildHistoryRecord.Kind) -> Color {
        switch kind {
        case .clean: .orange
        case .incremental: .blue
        case .unknown: .gray
        }
    }
}

enum BuildDurationText {
    /// "4.2 s", "1 min 30 s", "2 h 5 min".
    static func format(_ seconds: TimeInterval) -> String {
        let seconds = max(0, seconds)
        if seconds < 10 { return "\(seconds.formatted(.number.precision(.fractionLength(1)))) s" }
        let whole = Int(seconds.rounded())
        if whole < 60 { return "\(whole) s" }
        if whole < 3_600 { return whole % 60 == 0 ? "\(whole / 60) min" : "\(whole / 60) min \(whole % 60) s" }
        let minutes = whole / 60
        return minutes % 60 == 0 ? "\(minutes / 60) h" : "\(minutes / 60) h \(minutes % 60) min"
    }

    /// Short labels for the chart's axis: "30s", "2m", "1h".
    static func axis(_ seconds: Double) -> String {
        if seconds < 60 { return "\(Int(seconds))s" }
        if seconds < 3_600 { return "\((seconds / 60).formatted(.number.precision(.fractionLength(0...1))))m" }
        return "\((seconds / 3_600).formatted(.number.precision(.fractionLength(0...1))))h"
    }
}
