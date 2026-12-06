import Foundation
import TetherCore

/// The choices in the "New Simulator / New Android Emulator" sheet: a platform, a device type,
/// an OS or system image that can run it, and a name.
struct CreateSimulatorForm: Equatable {
    struct Choice: Identifiable, Hashable {
        var backendID: String
        var backendName: String
        var template: DeviceTemplate
        var id: String { "\(backendID)/\(template.id)" }

        /// Clean device label for the picker (strips hardware spec suffixes on Android templates).
        var displayName: String {
            CreateSimulatorForm.displayName(for: template)
        }

        /// Hardware spec summary extracted from Android templates (e.g. "2076 × 2152 · Foldable").
        var hardwareSpecs: String? {
            CreateSimulatorForm.hardwareSpecs(for: template)
        }
    }

    let catalogs: [BackendCatalog]
    private(set) var choiceID: Choice.ID?
    var runtimeID: OSRuntime.ID?
    private(set) var name = ""
    private var nameWasEdited = false

    /// Starts on the first device type of `platform` when given (File ▸ New … or + menu).
    init(catalogs: [BackendCatalog], platform: DevicePlatform? = nil) {
        self.catalogs = catalogs
        let first = choices.first { platform == nil || $0.template.platform == platform } ?? choices.first
        if let first { select(first.id) }
    }

    /// The platforms the catalogs can create devices for, in `DevicePlatform` order.
    static func platforms(in catalogs: [BackendCatalog]) -> [DevicePlatform] {
        let offered = Set(catalogs.flatMap { $0.catalog.templates.map(\.platform) })
        return DevicePlatform.allCases.filter(offered.contains)
    }

    /// Platforms offered in the sheet's platform selector.
    var availablePlatforms: [DevicePlatform] {
        Self.platforms(in: catalogs)
    }

    /// The currently active platform.
    var selectedPlatform: DevicePlatform? {
        selectedChoice?.template.platform ?? availablePlatforms.first
    }

    var isAndroid: Bool { selectedPlatform == .android }

    /// Every device type of every backend, in catalog order.
    var choices: [Choice] {
        catalogs.flatMap { catalog in
            catalog.catalog.templates.map { Choice(backendID: catalog.backendID, backendName: catalog.displayName, template: $0) }
        }
    }

    /// Device types belonging to `selectedPlatform`, so Apple and Android lists never collide.
    var choicesForSelectedPlatform: [Choice] {
        guard let platform = selectedPlatform else { return choices }
        return choices.filter { $0.template.platform == platform }
    }

    var selectedChoice: Choice? {
        choices.first { $0.id == choiceID }
    }

    /// Hardware spec summary for the selected Android profile, or nil on Apple platforms.
    var selectedDeviceSpecs: String? {
        selectedChoice?.hardwareSpecs
    }

    /// The OS versions or Android system images that can run the selected type, newest first.
    var runtimes: [OSRuntime] {
        guard let choice = selectedChoice,
              let catalog = catalogs.first(where: { $0.backendID == choice.backendID })
        else { return [] }
        return catalog.catalog.runtimes
            .filter { $0.supports(choice.template) }
            .sorted { $0.version.compare($1.version, options: .numeric) == .orderedDescending }
    }

    /// Switches to `platform` and selects its first device type.
    mutating func selectPlatform(_ platform: DevicePlatform) {
        guard selectedPlatform != platform else { return }
        if let first = choices.first(where: { $0.template.platform == platform }) {
            select(first.id)
        }
    }

    /// Picks a device type and the newest OS that runs it. The name follows the type until the
    /// person types their own.
    mutating func select(_ id: Choice.ID) {
        choiceID = id
        runtimeID = runtimes.first?.id
        if !nameWasEdited, let choice = selectedChoice {
            name = choice.displayName
        }
    }

    mutating func setName(_ newName: String) {
        name = newName
        nameWasEdited = !newName.isEmpty && newName != selectedChoice?.displayName
    }

    var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// The AVD folder/ID Tether will create for an Android emulator, e.g. "Pixel_9_Pro_Fold".
    var androidAVDIDPreview: String? {
        guard isAndroid else { return nil }
        return Self.androidAVDID(from: trimmedName)
    }

    /// Validation problem for the typed name, or nil when valid (or empty).
    var nameProblem: String? {
        guard isAndroid, !trimmedName.isEmpty, androidAVDIDPreview == nil else { return nil }
        return "Use at least one letter or digit in the emulator name."
    }

    var canCreate: Bool {
        selectedChoice != nil && runtimes.contains { $0.id == runtimeID } && !trimmedName.isEmpty && nameProblem == nil
    }

    // MARK: Platform-adapted labels

    var sheetTitle: String {
        isAndroid ? "New Android Emulator" : "New Simulator"
    }

    var devicePickerTitle: String {
        isAndroid ? "Device" : "Device Type"
    }

    var runtimePickerTitle: String {
        isAndroid ? "System Image" : "OS Version"
    }

    var missingRuntimeMessage: String {
        isAndroid
            ? "No compatible Android system image is installed. Install an arm64-v8a image in Android Studio’s SDK Manager or with sdkmanager."
            : "No installed OS can run this device type."
    }

    // MARK: Formatting helpers

    /// Extracts the clean display name from an Android template like
    /// "Pixel 9 Pro Fold (2076 × 2152 · Foldable)" -> "Pixel 9 Pro Fold".
    /// Apple templates keep their exact name (e.g. "iPad (A16)").
    static func displayName(for template: DeviceTemplate) -> String {
        guard template.platform == .android, let open = template.name.range(of: " (") else {
            return template.name
        }
        return String(template.name[..<open.lowerBound])
    }

    /// Extracts the hardware specs inside parentheses on an Android template.
    static func hardwareSpecs(for template: DeviceTemplate) -> String? {
        guard template.platform == .android,
              let open = template.name.range(of: " ("),
              template.name.hasSuffix(")")
        else { return nil }
        let inner = template.name[open.upperBound..<template.name.index(before: template.name.endIndex)]
        return inner.isEmpty ? nil : String(inner)
    }

    /// Mirrors `AndroidAVDFiles.avdID(from:)` so the form can preview and validate the AVD ID.
    static func androidAVDID(from displayName: String) -> String? {
        let trimmed = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        var result = ""
        var lastWasSeparator = false
        for scalar in trimmed.unicodeScalars {
            let isSafe = (scalar.value >= 0x30 && scalar.value <= 0x39)
                || (scalar.value >= 0x41 && scalar.value <= 0x5A)
                || (scalar.value >= 0x61 && scalar.value <= 0x7A)
                || scalar == "." || scalar == "-" || scalar == "_"
            if isSafe {
                result.unicodeScalars.append(scalar)
                lastWasSeparator = false
            } else if !lastWasSeparator {
                result.append("_")
                lastWasSeparator = true
            }
        }
        let cleaned = result.trimmingCharacters(in: CharacterSet(charactersIn: "_."))
        guard cleaned.contains(where: { $0.isASCII && ($0.isLetter || $0.isNumber) }) else { return nil }
        return cleaned
    }
}
