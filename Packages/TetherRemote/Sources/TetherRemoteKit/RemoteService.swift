@_exported import TetherRemoteFFI
import Foundation

/// How a Tether Mac shows up on the local network.
public enum RemoteService {
    /// Bonjour service type. The iOS app lists it under `NSBonjourServices`.
    public static let bonjourType = "_tether-remote._tcp"
    /// TXT record key for the host's stable identifier, so a client finds the Mac it paired with
    /// even after the Mac is renamed.
    public static let hostIDKey = "id"
    /// TXT record key for the protocol versions, "min-max".
    public static let versionsKey = "v"

    public static var versionsText: String {
        let versions = remoteProtocolVersions()
        return "\(versions.min)-\(versions.max)"
    }
}

/// A monotonic clock in microseconds, the time base of capture timestamps and pings.
public enum RemoteClock {
    public static func nowMicros() -> UInt64 {
        clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1_000
    }
}

extension Rejection: Error, LocalizedError {
    public var errorDescription: String? {
        switch self {
        case .versionMismatch:
            "This app and Tether on the Mac speak different protocol versions. Update both."
        case .wrongCode:
            "That code is not the one on the Mac. Check it and try again."
        case .pairingNotOpen:
            "Pairing is not open on the Mac. In Tether on the Mac, open Settings › Remote and click Pair New Device."
        case .pairingBusy:
            "Another device is pairing with the Mac right now. Try again in a moment."
        case .rateLimited(let retryAfterMs):
            "Too many wrong codes. Try again in \(max(1, Int((Double(retryAfterMs) / 1000).rounded(.up)))) s."
        case .notPaired:
            "This device is no longer paired with the Mac. Pair it again."
        case .authenticationFailed:
            "The Mac could not be verified. Pair it again."
        case .hostMismatch:
            "This is a different Mac than the one this device paired with."
        case .protocolViolation:
            "The connection broke the protocol."
        case .unavailable:
            "The Mac is not accepting connections."
        }
    }
}
