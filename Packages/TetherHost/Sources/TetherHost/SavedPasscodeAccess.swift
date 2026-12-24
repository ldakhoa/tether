import Foundation
import Synchronization
import TetherCore
import TetherRemoteHost

/// Which paired browsers may use a passcode saved on this Mac without Touch ID: all of them when the
/// person at the Mac allows that, else each one on the devices whose passcode was typed there with
/// Remember on, and worked. Whoever has that browser had the passcode, so using the saved one gives
/// them nothing new.
///
/// What a browser earned ends when the device's passcode is forgotten or replaced by another, and
/// when the browser is no longer paired. Only identifiers are kept, never a passcode.
public final class SavedPasscodeAccess: Sendable {
    /// The browsers' identifiers, by device.
    public typealias Record = [String: [String]]

    private let allowsAll: @Sendable () -> Bool
    private let save: @Sendable (Record) -> Void
    private let browsers: Mutex<[DeviceID: Set<String>]>

    /// - Parameters:
    ///   - record: What an earlier run saved.
    ///   - allowsAll: Whether every paired browser may. Read for each use, so that turning it off
    ///     counts at once.
    ///   - save: Keeps the record for the next run. Called after each change, in order.
    public init(
        _ record: Record = [:], allowsAll: @escaping @Sendable () -> Bool = { false },
        save: @escaping @Sendable (Record) -> Void = { _ in }
    ) {
        self.allowsAll = allowsAll
        self.save = save
        browsers = Mutex(Dictionary(uniqueKeysWithValues: record.map { (DeviceID($0.key), Set($0.value)) }))
    }

    /// With the record in a file only this user can read, for a host without preferences.
    public convenience init(file: URL, allowsAll: @escaping @Sendable () -> Bool) {
        let record = (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(Record.self, from: $0) }
        self.init(record ?? [:], allowsAll: allowsAll) { record in
            guard !record.isEmpty else {
                try? FileManager.default.removeItem(at: file)
                return
            }
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            guard let data = try? encoder.encode(record), (try? data.write(to: file, options: .atomic)) != nil else { return }
            try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
        }
    }

    public func allows(_ browser: String, on device: DeviceID) -> Bool {
        allowsAll() || browsers.withLock { $0[device]?.contains(browser) == true }
    }

    /// The device's passcode was typed in this browser, worked, and is saved now.
    func grant(_ browser: String, on device: DeviceID) {
        change { $0[device, default: []].insert(browser) }
    }

    /// The device's passcode was forgotten, or another one took its place.
    public func revoke(device: DeviceID) {
        change { $0[device] = nil }
    }

    /// Ends what a browser earned when `server` no longer has it paired. For a server that has not
    /// started yet.
    public func follow(_ server: RemoteControlServer) {
        keep(only: Set(server.pairedClients.map(\.id)))
        server.setOnUnpaired { [weak self] in self?.revoke(browsers: $0) }
    }

    func revoke(browsers gone: Set<String>) {
        change { browsers in
            for device in browsers.keys { browsers[device]?.subtract(gone) }
        }
    }

    func keep(only paired: Set<String>) {
        change { browsers in
            for device in browsers.keys { browsers[device]?.formIntersection(paired) }
        }
    }

    private func change(_ body: (inout [DeviceID: Set<String>]) -> Void) {
        browsers.withLock { browsers in
            let before = browsers
            body(&browsers)
            browsers = browsers.filter { !$0.value.isEmpty }
            guard browsers != before else { return }
            save(Dictionary(uniqueKeysWithValues: browsers.map { ($0.key.rawValue, $0.value.sorted()) }))
        }
    }
}
