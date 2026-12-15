import AVFoundation
import CoreGraphics
import Foundation
import TetherCore

/// State and actions behind the Accessibility tab: the audit of the current screen and the
/// VoiceOver navigator.
@Observable @MainActor
public final class AccessibilityModel {
    public enum Section: String, CaseIterable, Identifiable, Sendable {
        case audit
        case voiceOver
        case elements

        public var id: String { rawValue }

        public var title: String {
            switch self {
            case .audit: "Audit"
            case .voiceOver: "VoiceOver"
            case .elements: "Elements"
            }
        }

        /// Platform-idiomatic section name: TalkBack on Android, VoiceOver on Apple platforms.
        public func title(for platform: DevicePlatform) -> String {
            guard platform == .android else { return title }
            return switch self {
            case .audit: "Audit"
            case .voiceOver: "TalkBack"
            case .elements: "Elements"
            }
        }
    }

    public let session: any DeviceSession
    public let service: any AccessibilityService
    private let speaker: (any AnnouncementSpeaker)?
    /// How long to wait after Activate before reading the screen again.
    private let settleDelay: Duration

    public var section: Section = .audit {
        didSet { if section != .voiceOver { speaker?.stop() } }
    }
    public var errorMessage: String?

    // MARK: Audit

    /// Also check the screen at the largest accessibility text size.
    public var checksLargestText = false
    public private(set) var report: AccessibilityAuditReport?
    public private(set) var isAuditing = false
    public var selectedIssueID: AccessibilityIssue.ID?
    /// Outline every issue on the canvas, not only the selected one.
    public var showsAllIssues = false

    // MARK: VoiceOver

    public private(set) var stops: [VoiceOverStop] = []
    public private(set) var currentIndex: Int?
    public private(set) var isReadingStops = false
    public private(set) var hasReadStops = false
    /// Read each announcement aloud with the Mac's voice.
    public var speaks = false {
        didSet {
            if speaks { speakCurrent() } else { speaker?.stop() }
        }
    }

    public init(
        session: any DeviceSession,
        service: any AccessibilityService,
        speaker: (any AnnouncementSpeaker)? = nil,
        settleDelay: Duration = .milliseconds(900)
    ) {
        self.session = session
        self.service = service
        self.speaker = speaker
        self.settleDelay = settleDelay
    }

    public var isAndroid: Bool { session.device.platform == .android }

    /// "TalkBack" on Android, "VoiceOver" on Apple platforms.
    public var screenReaderName: String { isAndroid ? "TalkBack" : "VoiceOver" }

    /// Nil when the device can read its screen's elements; otherwise why the tab cannot work.
    public var unsupportedReason: String? {
        session.capabilities.contains(.uiTree)
            ? nil
            : "Tether can’t read the accessibility elements of \(session.device.kindPhrase), which the audit and the navigator are built on."
    }

    public var selectedIssue: AccessibilityIssue? {
        guard let selectedIssueID else { return nil }
        return report?.issues.first { $0.id == selectedIssueID }
    }

    public var current: VoiceOverStop? {
        currentIndex.flatMap { stops.indices.contains($0) ? stops[$0] : nil }
    }

    /// What the canvas should outline for the section on show.
    public var highlights: [AccessibilityHighlight] {
        switch section {
        case .elements: return []
        case .audit:
            if showsAllIssues { return allIssueHighlights }
            guard let issue = selectedIssue else { return [] }
            return issue.elements.enumerated().map { index, element in
                AccessibilityHighlight(
                    id: "\(issue.id)/\(index)", frame: element.frame, label: issue.title, kind: .issue(issue.severity)
                )
            }
        case .voiceOver:
            guard let current, let index = currentIndex else { return [] }
            return [
                AccessibilityHighlight(
                    id: "voiceover/\(index)", frame: current.frame, label: current.announcement, kind: .voiceOver
                )
            ]
        }
    }

    /// One outline per element, however many issues it has, so their labels do not pile up:
    /// the issues' ids joined, in the colour of the most severe.
    private var allIssueHighlights: [AccessibilityHighlight] {
        var order: [String] = []
        var found: [String: (frame: CGRect, issues: [AccessibilityIssue])] = [:]
        for issue in report?.issues ?? [] {
            for element in issue.elements {
                let key = "\(element.frame.minX),\(element.frame.minY),\(element.frame.width),\(element.frame.height)"
                if found[key] == nil {
                    order.append(key)
                    found[key] = (element.frame, [])
                }
                if found[key]?.issues.last?.id != issue.id { found[key]?.issues.append(issue) }
            }
        }
        return order.compactMap { key in
            guard let (frame, issues) = found[key] else { return nil }
            return AccessibilityHighlight(
                id: "all/" + key, frame: frame, label: issues.map(\.id).joined(separator: ", "),
                kind: .issue(issues.map(\.severity).min() ?? .notice)
            )
        }
    }

    // MARK: Audit actions

    public func runAudit() async {
        guard !isAuditing else { return }
        isAuditing = true
        errorMessage = nil
        defer { isAuditing = false }
        do {
            let report = try await service.audit(
                session, options: AccessibilityAuditOptions(contrast: true, largestText: checksLargestText)
            )
            self.report = report
            if let selected = selectedIssueID, !report.issues.contains(where: { $0.id == selected }) {
                selectedIssueID = nil
            }
        } catch is CancellationError {
        } catch {
            errorMessage = describe(error)
        }
    }

    public func select(_ issue: AccessibilityIssue?) {
        selectedIssueID = selectedIssueID == issue?.id ? nil : issue?.id
    }

    // MARK: VoiceOver actions

    /// Reads the screen again. Stays on the same element when it is still there.
    public func refreshStops() async {
        isReadingStops = true
        defer { isReadingStops = false }
        let previous = current
        do {
            let found = try await service.voiceOverStops(session)
            stops = found
            hasReadStops = true
            errorMessage = nil
            if let previous, let same = found.firstIndex(where: { $0.label == previous.label && $0.frame == previous.frame }) {
                move(to: same, speaking: false)
            } else {
                move(to: found.isEmpty ? nil : 0)
            }
        } catch is CancellationError {
        } catch {
            errorMessage = describe(error)
        }
    }

    public func next() { step(by: 1) }
    public func previous() { step(by: -1) }
    public func first() { move(to: stops.isEmpty ? nil : 0) }
    public func last() { move(to: stops.isEmpty ? nil : stops.count - 1) }

    public func nextHeading() {
        let start = (currentIndex ?? -1) + 1
        if let index = stops.indices.dropFirst(max(0, start)).first(where: { stops[$0].isHeading }) {
            move(to: index)
        }
    }

    public func previousHeading() {
        let end = currentIndex ?? stops.count
        if let index = stops.indices.prefix(max(0, end)).last(where: { stops[$0].isHeading }) {
            move(to: index)
        }
    }

    public func select(stopAt index: Int) {
        move(to: index)
    }

    /// Taps the current element's activation point, then reads the screen again.
    public func activate() async {
        guard let current else { return }
        do {
            try await service.activate(session, at: current.activationPoint)
        } catch {
            errorMessage = describe(error)
            return
        }
        try? await Task.sleep(for: settleDelay)
        await refreshStops()
    }

    private func step(by offset: Int) {
        guard !stops.isEmpty else { return }
        guard let currentIndex else {
            move(to: offset > 0 ? 0 : stops.count - 1)
            return
        }
        let target = currentIndex + offset
        if stops.indices.contains(target) { move(to: target) }
    }

    private func move(to index: Int?, speaking: Bool = true) {
        currentIndex = index
        if speaking { speakCurrent() }
    }

    private func speakCurrent() {
        guard speaks, section == .voiceOver, let current else { return }
        speaker?.speak(current.announcement)
    }
}

/// Speaks with the Mac's default voice, cutting off what it was saying.
@MainActor
public final class SystemAnnouncementSpeaker: AnnouncementSpeaker {
    private let synthesizer = AVSpeechSynthesizer()

    public init() {}

    public func speak(_ text: String) {
        synthesizer.stopSpeaking(at: .immediate)
        synthesizer.speak(AVSpeechUtterance(string: text))
    }

    public func stop() {
        synthesizer.stopSpeaking(at: .immediate)
    }
}
