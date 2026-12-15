import Foundation
import TetherCore

/// The choices in an Android emulator's Edit… sheet: its name, memory, processor cores and how
/// it starts. The internal storage is shown but can't change (see `EmulatorConfiguration`).
struct EditEmulatorForm: Equatable {
    let original: EmulatorConfiguration
    var configuration: EmulatorConfiguration
    /// Cores and memory of this Mac, which bound the choices.
    let hostCores: Int
    let hostMemoryMB: Int

    init(
        _ configuration: EmulatorConfiguration,
        hostCores: Int = ProcessInfo.processInfo.activeProcessorCount,
        hostMemoryMB: Int = Int(ProcessInfo.processInfo.physicalMemory >> 20)
    ) {
        original = configuration
        self.configuration = configuration
        self.hostCores = max(hostCores, 1)
        self.hostMemoryMB = hostMemoryMB
    }

    /// Common sizes up to half of this Mac's memory (at least 2 GB), and the current one.
    var memoryChoices: [Int] {
        let limit = max(hostMemoryMB / 2, 2048)
        let common = [1024, 1536, 2048, 3072, 4096, 6144, 8192, 12_288, 16_384].filter { $0 <= limit }
        return Array(Set(common + [original.memoryMB])).sorted()
    }

    /// One core up to every core of this Mac, and the current number.
    var coreChoices: [Int] {
        Array(Set(Array(1...hostCores) + [original.cores])).sorted()
    }

    var trimmedName: String { configuration.name.trimmingCharacters(in: .whitespacesAndNewlines) }

    var nameProblem: String? {
        if trimmedName.isEmpty { return "Enter a name." }
        if trimmedName.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) {
            return "The name must be on one line."
        }
        return nil
    }

    /// What Save writes: the settings with the name trimmed.
    var saved: EmulatorConfiguration {
        var saved = configuration
        saved.name = trimmedName
        return saved
    }

    var hasChanges: Bool { saved != original }
    var canSave: Bool { hasChanges && nameProblem == nil }

    /// Whether the next start will be a cold boot whatever the boot option says: the emulator
    /// can't resume a state saved with other hardware.
    var changesHardware: Bool {
        configuration.memoryMB != original.memoryMB || configuration.cores != original.cores
    }

    /// "512 MB", "1.5 GB", "2 GB".
    static func sizeLabel(megabytes: Int) -> String {
        guard megabytes >= 1024 else { return "\(megabytes) MB" }
        let gigabytes = Double(megabytes) / 1024
        return gigabytes.rounded() == gigabytes
            ? "\(Int(gigabytes)) GB" : "\(gigabytes.formatted(.number.precision(.fractionLength(0...1)))) GB"
    }

    static func title(of option: EmulatorConfiguration.BootOption) -> String {
        switch option {
        case .quickBoot: "Quick Boot"
        case .coldBoot: "Cold Boot"
        }
    }

    static func explanation(of option: EmulatorConfiguration.BootOption) -> String {
        switch option {
        case .quickBoot: "Starts where it left off, and saves its state when it shuts down."
        case .coldBoot: "Starts Android from the beginning every time. Slower, but never resumes a stuck state."
        }
    }
}

/// A simulator has its own identifier. Only an Android emulator needs an unused AVD ID.
struct DuplicateDeviceForm: Equatable {
    let isAndroid: Bool
    private let taken: Set<String>
    var name: String

    init(source: DeviceDescriptor, existing: [DeviceDescriptor]) {
        isAndroid = source.platform == .android
        let peers = existing.filter { $0.kind == source.kind }
        taken = Set(peers.map { (source.platform == .android ? $0.id.rawValue : $0.name).lowercased() })
        name = Self.suggestedName(for: source.name, taken: taken, isAndroid: isAndroid)
    }

    static func suggestedName(for name: String, taken: Set<String>, isAndroid: Bool) -> String {
        func free(_ candidate: String) -> Bool {
            let key = isAndroid ? CreateSimulatorForm.androidAVDID(from: candidate) : candidate
            return key.map { !taken.contains($0.lowercased()) } ?? false
        }
        let base = "\(name) Copy"
        if free(base) { return base }
        for number in 2...99 where free("\(base) \(number)") { return "\(base) \(number)" }
        return base
    }

    var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// The copy's AVD ID, made from the name as for a new emulator.
    var avdID: String? { isAndroid ? CreateSimulatorForm.androidAVDID(from: trimmedName) : nil }

    /// Why the name can't be used, or nil (also while it is empty: the button is just disabled).
    var nameProblem: String? {
        guard !trimmedName.isEmpty else { return nil }
        if trimmedName.rangeOfCharacter(from: .controlCharacters) != nil { return "The name must be on one line." }
        guard isAndroid else { return nil }
        guard let avdID else { return "Use at least one letter or digit in the emulator name." }
        if taken.contains(avdID.lowercased()) { return "An emulator with the AVD ID \(avdID) already exists." }
        return nil
    }

    var canDuplicate: Bool { !trimmedName.isEmpty && nameProblem == nil }
}
