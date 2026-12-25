import Darwin
import Foundation

extension SimulatorSandbox {
    /// The sandbox keeps the guest's preferences service out of reach. SpringBoard can miss
    /// a change made after it starts, leaving the accessibility bridge waiting for it forever.
    /// Set the same preference as GuestPreparation.accessibility on the stopped device.
    static func prepareAccessibility(dataPath: String, udid: String) throws(SimulatorSandboxFailure) {
        let data = SimulatorStateFile.dataDirectory(dataPath)
        let device = data.deletingLastPathComponent()
        guard UUID(uuidString: udid) != nil, device.lastPathComponent == udid, data.lastPathComponent == "data"
        else { throw .unusableFolder }
        // The worker already bound this data folder. Never replace it if it disappeared.
        let home = open(SimulatorStateFile.absolutePath(data), O_RDONLY | O_DIRECTORY | O_NOFOLLOW_ANY | O_CLOEXEC)
        guard home >= 0 else { throw .unusableFolder }
        defer { close(home) }
        do {
            let library = try childFolder("Library", in: home)
            defer { close(library) }
            let preferences = try childFolder("Preferences", in: library)
            defer { close(preferences) }
            try enableAccessibility(in: preferences)
        } catch {
            throw .unusableFolder
        }
    }

    /// A saved device can contain links. Open each folder relative to its checked parent.
    private static func childFolder(_ name: String, in parent: Int32) throws -> Int32 {
        guard mkdirat(parent, name, 0o700) == 0 || errno == EEXIST else { throw SimulatorSandboxFailure.unusableFolder }
        let folder = openat(parent, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard folder >= 0 else { throw SimulatorSandboxFailure.unusableFolder }
        return folder
    }

    private static func enableAccessibility(in folder: Int32) throws {
        let name = SimulatorGuest.accessibilityDomain + ".plist"
        let key = "ApplicationAccessibilityEnabled"
        var values = [String: Any]()
        if let bytes = try SimulatorStateFile.setting(name, in: folder) {
            guard let saved = try PropertyListSerialization.propertyList(from: bytes, format: nil) as? [String: Any]
            else { throw SimulatorSandboxFailure.unusableFolder }
            if saved[key] as? Bool == true { return }
            values = saved
        }
        values[key] = true
        let bytes = try PropertyListSerialization.data(fromPropertyList: values, format: .binary, options: 0)
        try SimulatorStateFile.replaceSetting(name, in: folder, with: bytes)
    }
}
