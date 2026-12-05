import Foundation

/// Why a view probe call failed. Every case reads as a sentence that says what to do.
public enum ViewProbeError: Error, Equatable, Sendable, LocalizedError {
    /// No running app with this bundle id carries the probe on the device.
    case notLaunchedWithProbe(String)
    /// The app's process has ended.
    case appNotRunning(String)
    /// The process is alive but nothing answers: iOS suspended it in the background, or a
    /// debugger stopped it.
    case appNotResponding(String)
    /// The probe answered, but the app's main thread did not in time.
    case mainThreadBusy(String)
    case timedOut(String)
    /// The probe speaks protocol versions this client does not.
    case versionMismatch(probe: ClosedRange<Int>, supported: ClosedRange<Int>)
    /// The view or layer is gone, or the id was never valid.
    case objectNotFound(UInt64)
    /// The layer has no area, or the app has no window to draw.
    case nothingToDraw(String)
    /// The connection closed during the call.
    case disconnected
    /// A frame larger than the limit; the connection was closed.
    case frameTooLarge(Int, limit: Int)
    /// The probe's socket path would be longer than a Unix socket allows (103 bytes).
    case socketPathTooLong(String)
    /// The probe library is not where the app said it is.
    case libraryMissing(String)
    /// The socket directory exists but is not private to this user.
    case unsafeDirectory(String)
    /// The probe reported an error this client has no case for.
    case probe(code: String, message: String)
    case malformedResponse(String)

    public var errorDescription: String? {
        switch self {
        case .notLaunchedWithProbe(let bundleID):
            "\(bundleID) is not running with Tether’s view probe. Relaunch it from Tether to inspect its views; apps opened another way (from the Home Screen or Xcode) cannot be read."
        case .appNotRunning(let name):
            "\(name) is no longer running. Launch it again from Tether."
        case .appNotResponding(let name):
            "\(name) is not answering. iOS suspends apps in the background, and a debugger can pause them: bring it to the foreground or resume it, then try again."
        case .mainThreadBusy(let name):
            "\(name)’s main thread is busy and did not answer in time. Wait for it to finish what it is doing and try again."
        case .timedOut(let operation):
            "The view probe did not answer \(operation) in time. The app may be busy, paused in the debugger, or suspended in the background."
        case .versionMismatch(let probe, let supported):
            probe.lowerBound > supported.upperBound
                ? "The app’s view probe speaks protocol \(probe.lowerBound)–\(probe.upperBound), newer than this Tether supports (\(supported.lowerBound)–\(supported.upperBound)). Update Tether."
                : "The app’s view probe speaks protocol \(probe.lowerBound)–\(probe.upperBound), older than this Tether supports (\(supported.lowerBound)–\(supported.upperBound)). Relaunch the app from Tether to load the current probe."
        case .objectNotFound(let id):
            "There is no view or layer with id \(id) any more. Read the hierarchy again for current ids."
        case .nothingToDraw(let reason):
            reason
        case .disconnected:
            "The connection to the view probe closed. The app may have quit; relaunch it from Tether."
        case .frameTooLarge(let size, let limit):
            "The view probe sent \(size) bytes in one message, more than the \(limit) Tether accepts."
        case .socketPathTooLong(let path):
            "The view probe’s socket path is too long for a Unix socket (\(path.utf8.count) bytes, at most 103): \(path). Use a shorter socket folder."
        case .libraryMissing(let path):
            "Tether’s view probe library is missing at \(path). Build it with Scripts/build-view-probe.sh."
        case .unsafeDirectory(let path):
            "The view probe folder \(path) can be read by other users or is owned by someone else, so Tether will not use it. Delete it and try again."
        case .probe(_, let message):
            "The view probe reported: \(message)"
        case .malformedResponse(let detail):
            "The view probe sent something Tether could not read (\(detail))."
        }
    }
}
