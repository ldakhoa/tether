import Foundation

extension Prompt {
    /// The button an answer taps.
    ///
    /// - `.accept` picks by role: Allow While Using App, then Allow Full Access ("Share All N
    ///   Contacts"), Allow, Continue, OK, Open. For **location** that is "Allow While Using App",
    ///   not "Allow Once": a one-time grant ends when the app goes to the background, so the
    ///   prompt would come back in the middle of an agent's run; pass `.role(.allowOnce)` for the
    ///   other. For **photos** and **calendars** it is "Allow Full Access", for **contacts** the
    ///   first step's "Continue" and then "Share All". Tracking: "Allow". Open in: "Open". With
    ///   no such role it takes the only button that is not Cancel or Don't Allow, and otherwise
    ///   refuses as ambiguous (an app alert with "Save" and "Don't Save" needs a label).
    /// - `.dismiss` picks Don't Allow (and "Ask App Not to Track"), then Cancel, Not Now, Close,
    ///   an action sheet's dismiss area, then a lone button (an alert with only OK), then the
    ///   limited choice (Contacts' second step, "Select Contacts", which has no refusal).
    /// - With the roles unknown (`matchedText` false), both fall back to the system's layout:
    ///   in a pair the negative button is on the left, in a column it is last. Accept does so
    ///   only for system prompts; an app's own alert or sheet then needs a label.
    /// - `.button` matches the label ignoring case and apostrophes, then a unique label start.
    ///
    /// Throws `PromptError.needsPerson` for Face ID, passcode, Apple Account and purchases.
    public func button(for choice: PromptChoice) throws -> PromptButton {
        guard !needsPerson else { throw PromptError.needsPerson(self) }
        let tappable = buttons.filter(\.isEnabled)
        switch choice {
        case .button(let label):
            let wanted = PromptVocabulary.normalize(label)
            if let exact = tappable.first(where: { PromptVocabulary.normalize($0.label) == wanted }) { return exact }
            let starts = tappable.filter { PromptVocabulary.normalize($0.label).hasPrefix(wanted) }
            if starts.count == 1 { return starts[0] }
            throw starts.isEmpty ? PromptError.noMatchingButton(choice, self) : PromptError.ambiguous(choice, self)
        case .role(let role):
            if let match = tappable.first(where: { $0.role == role }) { return match }
            throw PromptError.noMatchingButton(choice, self)
        case .accept:
            for role in Self.acceptRoles {
                if let match = tappable.first(where: { $0.role == role }) { return match }
            }
            let positive = tappable.filter { !Self.negativeRoles.contains($0.role) && !$0.isSynthetic }
            if positive.count == 1 { return positive[0] }
            if !matchedText, kind.isSystem, let byPosition = positional(accept: true, among: tappable) { return byPosition }
            throw positive.isEmpty ? PromptError.noMatchingButton(choice, self) : PromptError.ambiguous(choice, self)
        case .dismiss:
            for role in Self.dismissRoles {
                if let match = tappable.first(where: { $0.role == role }) { return match }
            }
            // A disabled or missing refusal must never turn dismiss into a grant.
            if kind == .permission, buttons.contains(where: { $0.role == .dontAllow }) {
                throw PromptError.noMatchingButton(choice, self)
            }
            if kind == .permission, tappable.count == 1, [.allow, .allowFullAccess, .allowWhileUsing, .allowOnce].contains(tappable[0].role) {
                throw PromptError.noMatchingButton(choice, self)
            }
            if !matchedText, let byPosition = positional(accept: false, among: tappable) { return byPosition }
            if tappable.count == 1 { return tappable[0] }
            // Contacts' second step has no refusal; the least it can share is a selection.
            if let least = tappable.first(where: { $0.role == .limitAccess }) { return least }
            throw tappable.isEmpty ? PromptError.noMatchingButton(choice, self) : PromptError.ambiguous(choice, self)
        }
    }

    static let acceptRoles: [PromptButtonRole] = [.allowWhileUsing, .allowFullAccess, .allow, .continue, .ok, .open]
    static let dismissRoles: [PromptButtonRole] = [.dontAllow, .cancel]
    static let negativeRoles: Set<PromptButtonRole> = [.dontAllow, .cancel, .limitAccess]

    /// Left or right of a pair; first or last of a column of two. Longer columns are ambiguous
    /// for accept (location's Allow Once / While Using / Don't Allow), but their last is dismiss.
    private func positional(accept: Bool, among buttons: [PromptButton]) -> PromptButton? {
        let real = buttons.filter { !$0.isSynthetic }
        if !accept, let synthetic = buttons.first(where: \.isSynthetic) { return synthetic }
        switch layout {
        case .pair:
            let ordered = real.sorted { $0.frame.minX < $1.frame.minX }
            return accept ? ordered.last : ordered.first
        case .stack, .sheet:
            let ordered = real.sorted { $0.frame.minY < $1.frame.minY }
            if accept { return ordered.count == 2 ? ordered.first : nil }
            return ordered.count >= 2 ? ordered.last : nil
        case .keypad, .none:
            return nil
        }
    }
}

extension PromptButton {
    /// The label given to a tap target the tree has no button for, such as the area around an
    /// action sheet that closes it.
    public static let dismissAreaLabel = "Dismiss (tap outside)"

    /// True for a target made up by the recogniser rather than read from the tree.
    public var isSynthetic: Bool { label == Self.dismissAreaLabel }
}
