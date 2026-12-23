import Darwin
import Foundation
import TetherCore

/// Finds the adb daemon of a running emulator and signs in to it, for a caller that makes its own
/// connection.
public enum EmulatorAdb {
    /// The loopback port the adb daemon of the emulator `id` answers on. Nil unless exactly one
    /// running emulator has that name, and nil for a dedicated worker's emulator in any process but
    /// the worker that started it. Reads files and may ask an emulator's console, so call it off
    /// the main thread.
    public static func port(of id: DeviceID) -> UInt16? {
        port(of: id, among: AndroidSDK.runningEmulators())
    }

    static func port(
        of id: DeviceID, among running: [RunningEmulator], startedHere: (Int32) -> Bool = EmulatorAdb.isChild
    ) -> UInt16? {
        let matches = running.filter { $0.avdName == id.rawValue }
        guard matches.count == 1, let emulator = matches.first,
              !DedicatedEmulator.isWorkerName(emulator.avdName) || startedHere(emulator.processID) else { return nil }
        return UInt16(exactly: emulator.adbPort)
    }

    /// Whether this process started process `pid`.
    static func isChild(_ pid: Int32) -> Bool {
        var information = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &information, size) == size else { return false }
        return information.pbi_ppid == UInt32(getpid())
    }

    /// The daemon's `token` signed with the adb key of the emulator `id`, or nil when there is no
    /// usable key. The token stands for a SHA-1 digest, and nothing of another length is signed.
    public static func sign(token: Data, for id: DeviceID) -> Data? {
        guard token.count == 20 else { return nil }
        return try? AdbKey.load(emulator: id.rawValue).sign(token: token)
    }
}
