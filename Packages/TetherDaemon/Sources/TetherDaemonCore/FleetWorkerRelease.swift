import Darwin
import Foundation
import Synchronization
import TetherRemoteHost

/// How `tether-fleet worker run` talks to a disposable worker it started. The supervisor sends
/// `SIGUSR1` to ask for an unclaimed device back; the worker answers only if no lease has started
/// (`FleetWorkerCapacity.release`). The handler is installed before the `supervision` event, so a
/// supervisor that waits for that event never kills an older daemon with the signal's default.
enum FleetWorkerRelease {
    /// Raised when the events a supervisor reads change in a way it must know about.
    static let version = "1"
    private static let count = Atomic<Int>(0)
    private static let source = Mutex<(any DispatchSourceSignal)?>(nil)

    /// Release requests received so far. The worker compares counts, so requests sent while it
    /// was busy are not lost and a burst counts once.
    static var requests: Int { count.load(ordering: .relaxed) }

    /// Only a worker that runs the release monitor answers, so only it announces supervision: a
    /// dedicated device that is started ahead or reserved from a pool. A cold single-use worker
    /// outside a pool never offers an unclaimed device back.
    static func answers(dedicated: Bool, warm: Bool, pool: URL?) -> Bool {
        dedicated && (warm || pool != nil)
    }

    static func install(output: DaemonOutput) {
        source.withLock { current in
            guard current == nil else { return }
            signal(SIGUSR1, SIG_IGN)
            let handler = DispatchSource.makeSignalSource(signal: SIGUSR1)
            handler.setEventHandler { count.add(1, ordering: .relaxed) }
            handler.resume()
            current = handler
        }
        output.emit("supervision", "Accepts release requests from a worker supervisor.", fields: ["version": version])
    }

    /// Says once that a lease started, so a supervisor can tell a held device from a ready one.
    /// It carries the generation only, never the holder.
    static func announceClaim(
        _ sessions: DeviceSessions, output: DaemonOutput, place: FleetWorkerPlace
    ) -> Task<Void, Never> {
        announceClaim(sessions) {
            output.emit("claimed", "A lease started on the disposable device.", fields: place.fields)
        }
    }

    /// Looks once a second, and once more when cancelled: a lease shorter than a second has
    /// already ended by then and is still announced, before the worker says how it retired.
    static func announceClaim(
        _ sessions: DeviceSessions, announce: @escaping @Sendable () -> Void
    ) -> Task<Void, Never> {
        Task {
            while !Task.isCancelled {
                if await sessions.workerClaimed {
                    announce()
                    return
                }
                do { try await Task.sleep(for: .seconds(1)) } catch { break }
            }
            if await sessions.workerClaimed { announce() }
        }
    }
}
