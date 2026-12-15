import CoreGraphics
import Foundation
import TetherCore

/// Finds the prompt or alert on screen in a device's accessibility tree, if any.
///
/// Structure first:
/// - **Who shows it.** On a simulator a system prompt makes SpringBoard the frontmost process, so
///   the tree's root is an `Application` with no label and nothing of the app is in it. An app's
///   own alert keeps the app's root, which carries the app's name.
/// - **Explicit containers.** Elements with the role `Alert`, `Sheet` or `Dialog` (what an
///   iPhone's XCUITest tree reports) are taken as the prompt.
/// - **Alert shape.** Otherwise the prompt is a group of action buttons (40–64 pt tall, at least
///   90 pt wide): two side by side of equal size, or a column of equal width, centred on the
///   screen, with the static text above them and inside their width as title and message.
///   Home-screen icons, list rows and the status bar never fit that shape.
/// - **Keypad.** Ten or more buttons labelled with a single digit are a passcode keypad.
/// - **Password field.** A secure text field in a system prompt asks for an account password.
///
/// Then text: `PromptVocabulary` names the kind, the permission, the app (the name in quotes in
/// the title) and each button's role. Text that names a prompt needing the person (Face ID,
/// purchase, Apple Account, passcode) is honoured even when the shape is unusual.
public struct PromptRecognizer: Sendable {
    public var vocabularies: [PromptVocabulary]

    public init(vocabularies: [PromptVocabulary] = [.english]) {
        self.vocabularies = vocabularies
    }

    /// The prompt on screen, or nil when none shows.
    public func recognize(_ root: UIElement, platform: DevicePlatform = .iOS) -> Prompt? {
        if platform == .android { return androidPermissionPrompt(in: root) }
        let screen = root.frame.isEmpty ? Self.bounds(of: root) : root.frame
        let isSystem = Self.isSystemRoot(root)
        let appName = isSystem ? nil : root.label

        if let keypad = keypad(in: root, screen: screen) { return keypad }

        let candidate: Candidate?
        if let container = Self.explicitContainer(in: root) {
            candidate = Self.candidate(inContainer: container, screen: screen)
        } else {
            candidate = Self.alertShape(in: root, screen: screen, isSystem: isSystem)
        }
        guard let candidate else {
            return textOnly(in: root, screen: screen, isSystem: isSystem)
        }
        var prompt = describe(candidate, isSystem: isSystem, appName: appName, root: root)
        if let region = Self.dismissRegion(in: root) {
            // iOS 26 shows a confirmation dialog as a menu over a dismiss region, with no Cancel
            // button: tapping outside the menu closes it.
            if prompt.kind == .appAlert { prompt.kind = .appActionSheet }
            prompt.layout = .sheet
            prompt.buttons.append(Self.dismissTarget(outside: prompt.frame, in: region.frame, screen: screen))
        }
        return prompt
    }

    /// The area around a popover menu that closes it ("dismiss popup", PopoverDismissRegion).
    static func dismissRegion(in root: UIElement) -> UIElement? {
        root.first { $0.identifier == "PopoverDismissRegion" || $0.label == "dismiss popup" }
    }

    /// A 44-point target in the dismiss region, above the menu or else below it.
    static func dismissTarget(outside menu: CGRect, in region: CGRect, screen: CGRect) -> PromptButton {
        let area = region.intersection(screen).isNull ? screen : region.intersection(screen)
        let top = area.minY + statusBarHeight
        let y = menu.minY - top >= 60 ? (top + menu.minY) / 2 : (menu.maxY + area.maxY) / 2
        let frame = CGRect(x: area.midX - 22, y: y - 22, width: 44, height: 44)
        return PromptButton(label: PromptButton.dismissAreaLabel, role: .cancel, frame: frame)
    }

    // MARK: Structure

    struct Candidate {
        var texts: [UIElement]
        var buttons: [UIElement]
        var layout: PromptLayout
        var hasSecureField: Bool
        var isSheet: Bool
    }

    /// SpringBoard: an application element with no label (it labels itself " ", which reads as
    /// none), or one named SpringBoard.
    static func isSystemRoot(_ root: UIElement) -> Bool {
        guard root.role == "Application" else { return false }
        guard let label = root.label?.trimmingCharacters(in: .whitespacesAndNewlines), !label.isEmpty else { return true }
        return label == "SpringBoard" || root.identifier == "com.apple.springboard"
    }

    static let containerRoles: Set<String> = ["Alert", "Sheet", "Dialog"]

    static func explicitContainer(in root: UIElement) -> UIElement? {
        root.first { element in
            element.role != "Application"
                && (containerRoles.contains(element.role) || element.traits.contains { ["alert", "dialog", "systemDialog"].contains($0) })
                && element.flattened().contains { $0.role == "Button" }
        }
    }

    static func candidate(inContainer container: UIElement, screen: CGRect) -> Candidate? {
        let elements = container.flattened().dropFirst()
        let buttons = elements.filter { $0.role == "Button" && !($0.label ?? "").isEmpty }
        guard !buttons.isEmpty else { return nil }
        let texts = elements.filter { isText($0) }
        let layout = Self.layout(of: Array(buttons))
        let isSheet = container.role == "Sheet" || container.frame.minY > screen.midY
        return Candidate(
            texts: Array(texts), buttons: Array(buttons), layout: isSheet ? .sheet : layout,
            hasSecureField: elements.contains(where: isSecureField), isSheet: isSheet)
    }

    static func isText(_ element: UIElement) -> Bool {
        (element.role == "StaticText" || element.role == "Heading") && !(element.label ?? element.value ?? "").isEmpty
    }

    static func isSecureField(_ element: UIElement) -> Bool {
        element.role == "SecureTextField" || (element.role == "TextField" && element.traits.contains("secureTextField"))
    }

    /// Below the status bar and Dynamic Island.
    static let statusBarHeight: CGFloat = 54

    static func isActionButton(_ element: UIElement, screen: CGRect) -> Bool {
        guard element.role == "Button", let label = element.label, !label.isEmpty else { return false }
        let frame = element.frame
        return frame.height >= 40 && frame.height <= 64 && frame.width >= 90
            && frame.minY >= screen.minY + statusBarHeight && frame.maxY <= screen.maxY + 1
    }

    /// The button group of an alert or a system prompt, and the text that goes with it.
    static func alertShape(in root: UIElement, screen: CGRect, isSystem: Bool) -> Candidate? {
        let all = root.flattened()
        let buttons = all.filter { isActionButton($0, screen: screen) }
        guard !buttons.isEmpty else { return nil }
        let groups = buttonGroups(buttons)
        // Centred on the screen; the lowest group wins (a prompt sits above what it covers in
        // reading order only by accident).
        let centred = groups.filter { abs(span($0).midX - screen.midX) <= 12 }
        guard let group = centred.max(by: { span($0).maxY < span($1).maxY }) else { return nil }
        let area = span(group)
        // An app's own full-width buttons (a sign-up screen's "Continue") are not an alert. In
        // the app's own tree an alert is narrower than the screen; SpringBoard's sheets may be
        // full width because nothing of the app is in that tree.
        if !isSystem && area.width > min(300, screen.width * 0.8) { return nil }
        let layout = layout(of: group)
        let isSheet = area.maxY > screen.minY + screen.height * 0.8 && layout != .pair && area.width > 300
        let texts = all.filter { element in
            guard isText(element) else { return false }
            let frame = element.frame
            guard frame.minY >= screen.minY + statusBarHeight, frame.maxY <= area.minY + 1 else { return false }
            guard frame.minX >= area.minX - 16, frame.maxX <= area.maxX + 16 else { return false }
            if isSystem { return true }
            // In the app's tree its own content is still there: only centred text close above
            // the buttons belongs to the alert.
            return abs(frame.midX - area.midX) <= 12
        }
        let chosen = isSystem ? texts : contiguousAbove(texts, top: area.minY, maxGap: 40)
        if !isSystem && chosen.isEmpty && !isSheet { return nil }
        let secure = all.contains { isSecureField($0) && $0.frame.maxY <= area.minY + 1 && $0.frame.minX >= area.minX - 16 }
        return Candidate(texts: chosen, buttons: group, layout: isSheet ? .sheet : layout, hasSecureField: secure, isSheet: isSheet)
    }

    /// Texts forming a column that ends just above `top`, each within `maxGap` of the next.
    static func contiguousAbove(_ texts: [UIElement], top: CGFloat, maxGap: CGFloat) -> [UIElement] {
        var result: [UIElement] = []
        var edge = top
        for text in texts.sorted(by: { $0.frame.maxY > $1.frame.maxY }) {
            guard edge - text.frame.maxY <= maxGap else { break }
            result.append(text)
            edge = min(edge, text.frame.minY)
        }
        return result.reversed()
    }

    /// Buttons grouped into rows of equal-sized neighbours and columns of equal width.
    static func buttonGroups(_ buttons: [UIElement]) -> [[UIElement]] {
        let sorted = buttons.sorted { ($0.frame.minY, $0.frame.minX) < ($1.frame.minY, $1.frame.minX) }
        var groups: [[UIElement]] = []
        for button in sorted {
            if let index = groups.firstIndex(where: { fits(button, after: $0) }) {
                groups[index].append(button)
            } else {
                groups.append([button])
            }
        }
        return groups
    }

    static func fits(_ button: UIElement, after group: [UIElement]) -> Bool {
        let frame = button.frame
        let close: (CGFloat, CGFloat) -> Bool = { abs($0 - $1) <= 2 }
        // Side by side with the group's last button: same row, same size, a small gap.
        if let last = group.last, close(last.frame.minY, frame.minY), close(last.frame.height, frame.height),
           close(last.frame.width, frame.width), frame.minX - last.frame.maxX >= 0, frame.minX - last.frame.maxX <= 24 {
            return true
        }
        // Below the group: same column and width, a small gap.
        let area = span(group)
        let sameColumn = close(area.minX, frame.minX) && close(area.width, frame.width)
        return sameColumn && frame.minY - area.maxY >= -1 && frame.minY - area.maxY <= 24
    }

    static func layout(of buttons: [UIElement]) -> PromptLayout {
        guard buttons.count > 1 else { return .stack }
        let rows = Set(buttons.map { Int($0.frame.minY.rounded()) })
        return rows.count == 1 ? .pair : .stack
    }

    static func span(_ elements: [UIElement]) -> CGRect {
        elements.dropFirst().reduce(elements.first?.frame ?? .zero) { $0.union($1.frame) }
    }

    static func bounds(of root: UIElement) -> CGRect {
        span(root.flattened().filter { !$0.frame.isEmpty })
    }

    // MARK: Keypad and text-only kinds

    /// A passcode keypad: ten or more buttons whose label starts with a lone digit ("2 ABC").
    func keypad(in root: UIElement, screen: CGRect) -> Prompt? {
        let keys = root.flattened().filter { element in
            guard element.role == "Button", let label = element.label?.trimmingCharacters(in: .whitespaces),
                  let first = label.first, first.isASCII, first.isNumber else { return false }
            return label.count == 1 || label.dropFirst().first == " "
        }
        let digits = Set(keys.compactMap { $0.label?.first })
        guard digits.count >= 10 else { return nil }
        let texts = root.flattened().filter { Self.isText($0) && $0.frame.maxY <= Self.span(keys).minY }
            .sorted { $0.frame.minY < $1.frame.minY }
        let textMatched = vocabularies.contains { vocabulary in texts.contains { vocabulary.kind(in: $0.label ?? "") == .passcode } }
        return Prompt(
            kind: .passcode, title: texts.first?.label, message: nil, buttons: [], layout: .keypad,
            frame: Self.span(keys), matchedText: textMatched)
    }

    /// Prompts with no buttons the shape finds, recognised from their text alone: a Face ID
    /// scan, a purchase sheet. Only kinds that need the person are taken this way, and only in
    /// SpringBoard's tree, so an app that merely mentions Face ID is not mistaken for one.
    func textOnly(in root: UIElement, screen: CGRect, isSystem: Bool) -> Prompt? {
        guard isSystem else { return nil }
        let texts = root.flattened().filter { element in
            (Self.isText(element) || element.role == "Image" || element.role == "GenericElement")
                && element.label != nil && element.frame.minY >= screen.minY + Self.statusBarHeight
        }
        for vocabulary in vocabularies {
            for text in texts {
                guard let kind = vocabulary.kind(in: text.label ?? ""), kind.needsPerson else { continue }
                let buttons = root.flattened().filter { $0.role == "Button" && $0.frame.minY >= text.frame.minY - 200 && $0.frame.height < 80 }
                return Prompt(
                    kind: kind, title: text.label, message: nil,
                    buttons: buttons.map { PromptButton(label: $0.label ?? "", role: vocabulary.role(ofButton: $0.label ?? "") ?? .other, frame: $0.frame, isEnabled: $0.isEnabled) },
                    layout: buttons.isEmpty ? .none : Self.layout(of: buttons), frame: text.frame, matchedText: true)
            }
        }
        return nil
    }

    // MARK: Text

    func describe(_ candidate: Candidate, isSystem: Bool, appName: String?, root: UIElement) -> Prompt {
        let texts = candidate.texts.sorted { ($0.frame.minY, $0.frame.minX) < ($1.frame.minY, $1.frame.minX) }
        let strings = texts.compactMap { $0.label ?? $0.value }
        let buttons = candidate.buttons.sorted { ($0.frame.minY, $0.frame.minX) < ($1.frame.minY, $1.frame.minX) }
        let all = strings.joined(separator: "\n")

        var kind: PromptKind?
        var permission: PromptPermission?
        var vocabulary: PromptVocabulary?
        var titleIndex = 0
        for candidateVocabulary in vocabularies {
            for (index, text) in strings.enumerated() {
                if let found = candidateVocabulary.permission(in: text) {
                    kind = .permission
                    permission = found
                } else if let found = candidateVocabulary.kind(in: text) {
                    kind = found
                } else {
                    continue
                }
                vocabulary = candidateVocabulary
                titleIndex = index
                break
            }
            if kind != nil { break }
        }
        // Buttons alone can tell the language and, for a few prompts, the kind.
        if vocabulary == nil {
            vocabulary = vocabularies.first { voc in buttons.contains { voc.role(ofButton: $0.label ?? "") != nil } }
        }
        let roles = buttons.map { vocabulary?.role(ofButton: $0.label ?? "") ?? .other }
        if kind == nil, let vocabulary {
            kind = vocabulary.kind(in: all) ?? buttons.lazy.compactMap { vocabulary.kind(in: $0.label ?? "") }.first
        }

        if candidate.hasSecureField && isSystem && (kind == nil || kind == .systemAlert) {
            kind = .appleAccount
        }
        let resolvedKind: PromptKind
        if let kind {
            // A biometric word in an app's own alert is the app talking about Face ID, not the
            // system asking for a scan.
            resolvedKind = (kind.needsPerson && !isSystem && kind != .appleAccount) ? (candidate.isSheet ? .appActionSheet : .appAlert) : kind
        } else if isSystem {
            resolvedKind = .systemAlert
        } else {
            resolvedKind = candidate.isSheet ? .appActionSheet : .appAlert
        }
        if resolvedKind == .permission, permission == nil { permission = .other }

        let title = strings.isEmpty ? nil : strings[titleIndex]
        var messageParts = strings
        if !messageParts.isEmpty { messageParts.remove(at: titleIndex) }
        let promptButtons = zip(buttons, roles).map { button, role in
            PromptButton(label: button.label ?? "", role: role, frame: button.frame, isEnabled: button.isEnabled)
        }
        let frame = Self.span(texts + buttons)
        return Prompt(
            kind: resolvedKind,
            permission: resolvedKind == .permission ? permission : nil,
            app: Self.quotedName(in: title) ?? Self.quotedName(in: all) ?? (resolvedKind.isSystem ? nil : appName),
            title: title,
            message: messageParts.isEmpty ? nil : messageParts.joined(separator: "\n"),
            buttons: promptButtons,
            layout: candidate.layout,
            frame: frame,
            matchedText: vocabulary != nil
        )
    }

    /// The first name in curly or straight double quotes: “Prompts Fixture”.
    static func quotedName(in text: String?) -> String? {
        guard let text else { return nil }
        for (open, close) in [("\u{201C}", "\u{201D}"), ("\"", "\""), ("\u{00AB}", "\u{00BB}"), ("\u{300C}", "\u{300D}")] {
            guard let start = text.range(of: open), let end = text.range(of: close, range: start.upperBound..<text.endIndex) else { continue }
            let name = text[start.upperBound..<end.lowerBound].trimmingCharacters(in: .whitespaces)
            if !name.isEmpty { return name }
        }
        return nil
    }
}
