import SwiftUI
import TetherCore

/// The Accessibility tab: an audit of the screen the device shows, and a navigator that steps
/// through it the way VoiceOver would.
///
/// `highlight` receives the rectangles to outline on the canvas (upright display points) each
/// time they change, and an empty list when the tab goes away.
public struct AccessibilityTab: View {
    @State private var model: AccessibilityModel
    private let highlight: @MainActor ([AccessibilityHighlight]) -> Void

    public init(model: AccessibilityModel, highlight: @escaping @MainActor ([AccessibilityHighlight]) -> Void = { _ in }) {
        _model = State(initialValue: model)
        self.highlight = highlight
    }

    public init(
        session: any DeviceSession,
        service: any AccessibilityService,
        highlight: @escaping @MainActor ([AccessibilityHighlight]) -> Void = { _ in }
    ) {
        self.init(
            model: AccessibilityModel(session: session, service: service, speaker: SystemAnnouncementSpeaker()),
            highlight: highlight
        )
    }

    public var body: some View {
        if let reason = model.unsupportedReason {
            UnsupportedView(title: "Accessibility Unavailable", systemImage: "accessibility", message: reason)
        } else {
            AccessibilityContent(model: model)
                .onAppear { highlight(model.highlights) }
                .onChange(of: model.highlights) { _, highlights in highlight(highlights) }
                .onDisappear {
                    model.speaks = false
                    highlight([])
                }
        }
    }
}

private struct AccessibilityContent: View {
    @Bindable var model: AccessibilityModel

    var body: some View {
        VStack(spacing: 0) {
            Picker("Section", selection: $model.section) {
                ForEach(AccessibilityModel.Section.allCases.filter { $0 != .elements || model.service.elementAction != nil }) {
                    Text($0.title(for: model.session.device.platform)).tag($0)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(.horizontal, 10)
            .padding(.top, 10)
            .padding(.bottom, 4)
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            switch model.section {
            case .audit: AuditSection(model: model)
            case .voiceOver: NavigatorSection(model: model)
            case .elements:
                if let execute = model.service.elementAction {
                    ElementControls(session: model.session, execute: execute)
                }
            }
        }
    }
}

// MARK: Audit

private struct AuditSection: View {
    @Bindable var model: AccessibilityModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                InspectorCard {
                    InspectorRow(model.isAndroid ? "Largest Font Size" : "Largest Text Size", systemImage: "textformat.size") {
                        Toggle(model.isAndroid ? "Check with the largest font size" : "Check with the largest text size",
                               isOn: $model.checksLargestText)
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.mini)
                    }
                    .help(model.isAndroid
                        ? "Also switches the device to the largest Android font scale for a few seconds, reads the screen again and switches back."
                        : "Also switches the device to the largest accessibility text size for a few seconds, reads the screen again and switches back.")
                    RowDivider()
                    HStack {
                        Button {
                            Task { await model.runAudit() }
                        } label: {
                            Text(model.isAuditing ? "Auditing…" : "Run Audit")
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(model.isAuditing)
                        if model.isAuditing {
                            ProgressView().controlSize(.small)
                        }
                    }
                    .frame(minHeight: 44)
                }
                if let report = model.report {
                    ReportView(model: model, report: report)
                } else {
                    Text("Checks the screen the device shows now: labels, touch targets, text contrast, images and repeated labels.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 4)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(10)
        }
    }
}

private struct ReportView: View {
    @Bindable var model: AccessibilityModel
    let report: AccessibilityAuditReport

    var body: some View {
        InspectorCard {
            InspectorRow(summary, systemImage: report.issues.isEmpty ? "checkmark.circle" : "list.bullet") {
                Button("Copy Report", systemImage: "doc.on.doc") { Pasteboard.copy(report.text) }
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .help("Copy the report as text")
            }
            RowDivider()
            InspectorRow("Show All on Canvas", systemImage: "rectangle.dashed") {
                Toggle("Show all issues on the canvas", isOn: $model.showsAllIssues)
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .controlSize(.mini)
            }
            .disabled(report.issues.isEmpty)
        }
        ForEach(AccessibilitySeverity.allCases, id: \.self) { severity in
            let issues = report.issues.filter { $0.severity == severity }
            if !issues.isEmpty {
                InspectorCard("\(severity.title) (\(issues.count))") {
                    ForEach(Array(issues.enumerated()), id: \.element.id) { index, issue in
                        if index > 0 { RowDivider() }
                        IssueRow(issue: issue, isSelected: model.selectedIssueID == issue.id) {
                            model.select(issue)
                        }
                    }
                }
            }
        }
        if !report.notes.isEmpty {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(report.notes, id: \.self) { note in
                    Text(note)
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            .padding(.horizontal, 4)
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var summary: String {
        if report.issues.isEmpty { return "No issues in \(report.elementsChecked) elements" }
        let parts = AccessibilitySeverity.allCases.compactMap { severity -> String? in
            let n = report.count(severity)
            guard n > 0 else { return nil }
            let word = n == 1 ? String(severity.title.dropLast()).lowercased() : severity.title.lowercased()
            return "\(n) \(word)"
        }
        return parts.joined(separator: ", ")
    }
}

extension AccessibilitySeverity {
    var tint: Color {
        switch self {
        case .error: .red
        case .warning: .orange
        case .notice: .blue
        }
    }
}

private struct IssueRow: View {
    let issue: AccessibilityIssue
    let isSelected: Bool
    let select: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button(action: select) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: issue.severity.systemImage)
                        .foregroundStyle(issue.severity.tint)
                        .frame(width: 20)
                        .accessibilityLabel(String(issue.severity.title.dropLast()))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(issue.title)
                            .lineLimit(isSelected ? nil : 2)
                            .fixedSize(horizontal: false, vertical: true)
                        Text(issue.elements.map(\.name).joined(separator: ", "))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(isSelected ? 4 : 1)
                            .truncationMode(.tail)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 8)
                .padding(.horizontal, 6)
                .background(isSelected ? AnyShapeStyle(.tint.opacity(0.18)) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 8))
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .padding(.horizontal, -6)
            .accessibilityAddTraits(isSelected ? .isSelected : [])
            if isSelected {
                IssueDetails(issue: issue)
                    .padding(.leading, 28)
                    .padding(.bottom, 10)
            }
        }
    }
}

private struct IssueDetails: View {
    let issue: AccessibilityIssue

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let detail = issue.detail {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(detail)
                    if issue.isEstimate {
                        Text("Estimate")
                            .font(.caption2.weight(.semibold))
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(.fill.tertiary, in: .capsule)
                            .help("Read from the screenshot’s pixels, not from the colours the app set.")
                    }
                }
                .foregroundStyle(.secondary)
            }
            section("Why it matters", issue.why)
            section("How to fix it", issue.fix)
        }
        .font(.callout)
        .textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func section(_ title: String, _ text: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            Text(text)
        }
    }
}

// MARK: VoiceOver

private struct NavigatorSection: View {
    @Bindable var model: AccessibilityModel
    @FocusState private var isFocused: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ScrollViewReader { scroller in
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Label(
                        "Reproduces \(model.screenReaderName) from the accessibility tree; it isn’t the real \(model.screenReaderName), and an app that sets its own reading order may be read differently.",
                        systemImage: "info.circle"
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 4)
                    .fixedSize(horizontal: false, vertical: true)
                    CurrentCard(model: model)
                    ControlsCard(model: model)
                    if !model.stops.isEmpty {
                        StopList(model: model)
                    }
                }
                .padding(10)
            }
            .onChange(of: model.currentIndex) { _, index in
                guard let index else { return }
                withAnimation(reduceMotion ? nil : .default) { scroller.scrollTo(index, anchor: .center) }
            }
        }
        .focusable()
        .focusEffectDisabled()
        .focused($isFocused)
        .onKeyPress(phases: .down, action: handle)
        .task {
            isFocused = true
            if !model.hasReadStops { await model.refreshStops() }
        }
    }

    /// While the tab has focus: → and ← step, ↓ and ↑ jump between headings, Home and End go to
    /// the first and last element, Return or Space activates, R reads the screen again.
    private func handle(_ press: KeyPress) -> KeyPress.Result {
        guard press.modifiers.isDisjoint(with: [.command, .control, .option]) else { return .ignored }
        switch press.key {
        case .rightArrow: model.next()
        case .leftArrow: model.previous()
        case .downArrow: model.nextHeading()
        case .upArrow: model.previousHeading()
        case .home: model.first()
        case .end: model.last()
        case .return, .space: Task { await model.activate() }
        default:
            if press.characters.lowercased() == "r" {
                Task { await model.refreshStops() }
            } else {
                return .ignored
            }
        }
        return .handled
    }
}

private struct CurrentCard: View {
    let model: AccessibilityModel

    var body: some View {
        InspectorCard(position) {
            if let stop = model.current {
                Text(stop.announcement)
                    .font(.body.weight(.medium))
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let label = stop.label { detailRow("Label", label) }
                if let value = stop.value { detailRow("Value", value) }
                if !stop.traits.isEmpty { detailRow("Traits", stop.traits.joined(separator: ", ")) }
                if let hint = stop.hint { detailRow("Hint", hint) }
            } else {
                Text(model.isReadingStops ? "Reading the screen…" : "Nothing on screen for \(model.screenReaderName) to read.")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            }
        }
    }

    private var position: String {
        guard let index = model.currentIndex else { return "Now Reading" }
        return "Now Reading · \(index + 1) of \(model.stops.count)"
    }

    private func detailRow(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            RowDivider()
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(title)
                    .foregroundStyle(.secondary)
                    .frame(width: 44, alignment: .leading)
                Text(value)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .font(.callout)
            .padding(.vertical, 7)
        }
    }
}

private struct ControlsCard: View {
    @Bindable var model: AccessibilityModel

    var body: some View {
        InspectorCard {
            HStack(spacing: 2) {
                control("First Element", "backward.end", key: "Home") { model.first() }
                control("Previous Heading", "chevron.up.2", key: "↑") { model.previousHeading() }
                control("Previous Element", "chevron.left", key: "←") { model.previous() }
                control("Next Element", "chevron.right", key: "→") { model.next() }
                control("Next Heading", "chevron.down.2", key: "↓") { model.nextHeading() }
                control("Last Element", "forward.end", key: "End") { model.last() }
            }
            .frame(maxWidth: .infinity, minHeight: 40)
            .disabled(model.stops.isEmpty)
            RowDivider()
            HStack(spacing: 8) {
                Button {
                    Task { await model.activate() }
                } label: {
                    Label("Activate", systemImage: "hand.tap")
                }
                .help("Tap the element’s centre, as \(model.screenReaderName)’s double tap does (Return)")
                .disabled(model.current == nil)
                Spacer(minLength: 0)
                Toggle(isOn: $model.speaks) {
                    Label("Speak", systemImage: model.speaks ? "speaker.wave.2.fill" : "speaker.slash")
                }
                .toggleStyle(.button)
                .labelStyle(.iconOnly)
                .help("Read each announcement aloud with this Mac’s voice")
                Button {
                    Task { await model.refreshStops() }
                } label: {
                    Label("Refresh", systemImage: "arrow.clockwise")
                }
                .labelStyle(.iconOnly)
                .help("Read the screen again (R)")
                .disabled(model.isReadingStops)
            }
            .buttonStyle(.borderless)
            .frame(minHeight: 44)
        }
    }

    private func control(_ title: String, _ symbol: String, key: String, action: @escaping () -> Void) -> some View {
        Button(title, systemImage: symbol, action: action)
            .labelStyle(.iconOnly)
            .buttonStyle(.borderless)
            .frame(maxWidth: .infinity, minHeight: 32)
            .contentShape(.rect)
            .help("\(title) (\(key))")
    }
}

private struct StopList: View {
    let model: AccessibilityModel

    var body: some View {
        InspectorCard("Reading Order") {
            ForEach(Array(model.stops.enumerated()), id: \.offset) { index, stop in
                if index > 0 { RowDivider() }
                Button {
                    model.select(stopAt: index)
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(index + 1)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                            .frame(width: 22, alignment: .trailing)
                        Image(systemName: stop.isHeading ? "textformat" : "circle.fill")
                            .font(.system(size: stop.isHeading ? 11 : 4))
                            .foregroundStyle(.secondary)
                            .frame(width: 12)
                            .accessibilityHidden(true)
                        Text(stop.announcement)
                            .lineLimit(1)
                            .truncationMode(.tail)
                        Spacer(minLength: 0)
                    }
                    .padding(.vertical, 6)
                    .padding(.horizontal, 6)
                    .background(
                        model.currentIndex == index ? AnyShapeStyle(.tint.opacity(0.18)) : AnyShapeStyle(.clear),
                        in: .rect(cornerRadius: 8)
                    )
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .padding(.horizontal, -6)
                .accessibilityAddTraits(model.currentIndex == index ? .isSelected : [])
                .id(index)
            }
        }
    }
}
