import Foundation
import TetherCore

/// The choices in the "New Simulator" sheet: a device type, an OS that can run it, a name.
struct CreateSimulatorForm: Equatable {
    struct Choice: Identifiable, Hashable {
        var backendID: String
        var backendName: String
        var template: DeviceTemplate
        var id: String { "\(backendID)/\(template.id)" }
    }

    let catalogs: [BackendCatalog]
    private(set) var choiceID: Choice.ID?
    var runtimeID: OSRuntime.ID?
    private(set) var name = ""
    private var nameWasEdited = false

    init(catalogs: [BackendCatalog]) {
        self.catalogs = catalogs
        if let first = choices.first { select(first.id) }
    }

    /// Every device type of every backend, in catalog order.
    var choices: [Choice] {
        catalogs.flatMap { catalog in
            catalog.catalog.templates.map { Choice(backendID: catalog.backendID, backendName: catalog.displayName, template: $0) }
        }
    }

    var selectedChoice: Choice? {
        choices.first { $0.id == choiceID }
    }

    /// The OS versions that can run the selected type, newest first.
    var runtimes: [OSRuntime] {
        guard let choice = selectedChoice,
              let catalog = catalogs.first(where: { $0.backendID == choice.backendID })
        else { return [] }
        return catalog.catalog.runtimes
            .filter { $0.supports(choice.template) }
            .sorted { $0.version.compare($1.version, options: .numeric) == .orderedDescending }
    }

    /// Picks a device type and the newest OS that runs it. The name follows the type until the
    /// person types their own.
    mutating func select(_ id: Choice.ID) {
        choiceID = id
        runtimeID = runtimes.first?.id
        if !nameWasEdited, let choice = selectedChoice { name = choice.template.name }
    }

    mutating func setName(_ newName: String) {
        name = newName
        nameWasEdited = !newName.isEmpty && newName != selectedChoice?.template.name
    }

    var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    var canCreate: Bool {
        selectedChoice != nil && runtimes.contains { $0.id == runtimeID } && !trimmedName.isEmpty
    }
}
