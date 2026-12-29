import Foundation
import Observation
import TetherCore

/// State and actions behind the User Defaults sheet: what one installed app has saved in its
/// preferences, and the edits a person makes to it.
///
/// A change goes to the device's files at once. A running app may keep using what it loaded
/// (see `AppActionsSession.setUserDefault`), so the sheet offers to launch the app again.
@Observable @MainActor
public final class UserDefaultsModel: Identifiable {
    /// What a person is typing in the editor: a new key, or the value of an existing one.
    public struct Draft: Identifiable, Equatable, Sendable {
        public let id = UUID()
        /// The domain it is saved in.
        public var domain: String
        public var isNew: Bool
        public var key: String
        public var kind: DefaultsValue.Kind
        public var text: String

        /// The text a new value of `kind` starts with.
        static func starterText(for kind: DefaultsValue.Kind) -> String {
            switch kind {
            case .string, .data: ""
            case .integer: "0"
            case .real: "0.0"
            case .bool: "true"
            case .date: DefaultsValue.date(Date()).editableText
            case .array: "[]"
            case .dictionary: "{}"
            }
        }
    }

    public let app: AppInfo
    public nonisolated var id: String { app.bundleID }

    private let session: any AppActionsSession

    /// The app's own domain first, then its app groups.
    public private(set) var domains: [DefaultsDomainContents] = []
    /// The name of the domain shown; the app's own when nil or when no domain has this name.
    public var selectedDomainName: String?
    public var searchText = ""
    public private(set) var isLoading = false
    /// True once the first load has finished, whether or not it worked.
    public private(set) var hasLoaded = false
    /// The last failure of a load or an action. The view shows it until dismissed.
    public var errorMessage: String?
    /// True once something was saved or deleted since the sheet opened: the cue to relaunch.
    public private(set) var hasChanged = false
    public private(set) var isRelaunching = false
    /// True after a relaunch that came after the last change.
    public private(set) var isRelaunched = false
    /// The editor's content, or nil while it is closed.
    public var draft: Draft?
    public private(set) var isSaving = false

    public init(app: AppInfo, session: any AppActionsSession) {
        self.app = app
        self.session = session
    }

    // MARK: What is shown

    /// The domain shown.
    public var selectedDomain: DefaultsDomainContents? {
        domains.first { $0.domain.name == selectedDomainName } ?? domains.first
    }

    /// The entries of the shown domain that the filter lets through: those whose key or value
    /// contains the text, ignoring case and accents.
    public var visibleEntries: [DefaultsEntry] {
        guard let entries = selectedDomain?.entries else { return [] }
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return entries }
        return entries.filter { entry in
            entry.key.localizedStandardContains(query) || entry.value.summary.localizedStandardContains(query)
                || entry.value.kind.rawValue.localizedStandardContains(query)
        }
    }

    /// "App" for the app's own domain, "App Group" for the others, for the picker.
    public func title(of domain: DefaultsDomain) -> String {
        switch domain.kind {
        case .app: "App"
        case .appGroup: domain.name
        }
    }

    // MARK: Loading

    public func refresh() async {
        isLoading = true
        defer {
            isLoading = false
            hasLoaded = true
        }
        do {
            let contents = try await session.userDefaults(of: app.bundleID, in: nil)
            domains = contents
            if let name = selectedDomainName, !contents.contains(where: { $0.domain.name == name }) {
                selectedDomainName = nil
            }
        } catch is CancellationError {
        } catch {
            errorMessage = describe(error)
        }
    }

    // MARK: Editing

    /// Opens the editor on a new key in the shown domain.
    public func beginAdding() {
        guard let domain = selectedDomain?.domain.name else { return }
        draft = Draft(domain: domain, isNew: true, key: "", kind: .string, text: "")
    }

    /// Opens the editor on `entry` of the shown domain.
    public func beginEditing(_ entry: DefaultsEntry) {
        guard let domain = selectedDomain?.domain.name else { return }
        draft = Draft(domain: domain, isNew: false, key: entry.key, kind: entry.value.kind, text: entry.value.editableText)
    }

    /// Changes the kind of the value being edited. The text stays when it also reads as the new
    /// kind; otherwise it starts over from that kind's starting text.
    public func changeDraftKind(to kind: DefaultsValue.Kind) {
        guard var draft, draft.kind != kind else { return }
        if case .failure = DefaultsValue.parse(draft.text, as: kind) {
            draft.text = Draft.starterText(for: kind)
        }
        draft.kind = kind
        self.draft = draft
    }

    /// Why the editor's content cannot be saved yet, in a sentence; nil when it can.
    public var draftProblem: String? {
        guard let draft else { return nil }
        guard !draft.key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return draft.isNew ? "Give the key a name." : "A preference needs a key."
        }
        if draft.isNew, domains.first(where: { $0.domain.name == draft.domain })?.entries.contains(where: { $0.key == draft.key }) == true {
            return "\(draft.key) already exists. Edit it from the list instead."
        }
        if case .failure(let problem) = DefaultsValue.parse(draft.text, as: draft.kind) { return problem.message }
        return nil
    }

    public var canSaveDraft: Bool { draft != nil && draftProblem == nil && !isSaving }

    /// Saves the editor's content, reloads, and closes the editor. Returns whether it worked;
    /// when it did not, the editor stays open and `errorMessage` says why.
    @discardableResult
    public func saveDraft() async -> Bool {
        guard let draft, canSaveDraft, case .success(let value) = DefaultsValue.parse(draft.text, as: draft.kind) else { return false }
        isSaving = true
        defer { isSaving = false }
        do {
            try await session.setUserDefault(value, forKey: draft.key, in: draft.domain, of: app.bundleID)
        } catch {
            errorMessage = describe(error)
            return false
        }
        noteChange()
        self.draft = nil
        await refresh()
        return true
    }

    public func remove(_ entry: DefaultsEntry) async {
        guard let domain = selectedDomain?.domain.name else { return }
        do {
            try await session.removeUserDefault(forKey: entry.key, in: domain, of: app.bundleID)
            noteChange()
        } catch {
            errorMessage = describe(error)
        }
        await refresh()
    }

    // MARK: Relaunching

    /// Quits the app if it is running and starts it again, so it reads what is saved now.
    public func relaunch() async {
        isRelaunching = true
        defer { isRelaunching = false }
        do {
            PersonInput.shared.note(session.device.id)
            try await session.launchApp(bundleID: app.bundleID, options: AppLaunchOptions(terminateRunning: true))
            isRelaunched = true
        } catch {
            errorMessage = describe(error)
        }
    }

    private func noteChange() {
        hasChanged = true
        isRelaunched = false
    }
}
