import Darwin
import Foundation
import Synchronization
import TetherCore

struct PanelStreamHealth {
    private var lastSignal: ContinuousClock.Instant
    private var waitingSince: ContinuousClock.Instant?
    private(set) var delivered = false

    init(opened: ContinuousClock.Instant) {
        lastSignal = opened
        waitingSince = opened
    }

    mutating func senderReport(at now: ContinuousClock.Instant) {
        lastSignal = now
    }

    mutating func packet(at now: ContinuousClock.Instant) {
        if waitingSince == nil { waitingSince = now }
    }

    mutating func picture(at now: ContinuousClock.Instant) {
        delivered = true
        lastSignal = now
        waitingSince = nil
    }

    func expired(at now: ContinuousClock.Instant, after silence: Duration = .seconds(5)) -> Bool {
        now - (waitingSince ?? lastSignal) > silence
    }
}

/// Turns a stream's RTP timestamps, 32 bits of a 24 kHz clock that wrap after two days, into
/// seconds that keep counting.
struct PanelMediaTime {
    static let ticksPerSecond = 24_000.0

    private var last: UInt32?
    private var ticks: Int64 = 0

    mutating func seconds(at timestamp: UInt32) -> TimeInterval {
        if let last { ticks += Int64(Int32(bitPattern: timestamp &- last)) }
        last = timestamp
        return TimeInterval(ticks) / Self.ticksPerSecond
    }
}

/// The CoreDevice display stream of one panel of a device with several (a foldable phone).
struct PanelStream: Sendable {
    let helper: URL
    let identifier: String
    let address: String
    let panel: Int
    /// The panel's size in pixels, to cut the padding of the coded pictures off.
    let screen: PanelResolution
    /// Where the helper records the stream, so that the next one can stop it when this one was slow to.
    let ledger: StreamLedger
    /// Starts the stream in tests; nil starts it with the helper.
    var starter: (any DeviceStreamStarter)?
    var monitor: DeviceStreamMonitor?

    func run(attached: @escaping @Sendable () -> Bool, receive: @escaping @Sendable (DisplayFrame) -> Bool) async -> Bool {
        let starter = starter ?? HelperStreamStarter(helper: helper, arguments: ["--stream", identifier, String(panel)],
                                                     options: ["--ledger", ledger.folder.path])
        let connection = DeviceStreamConnection(address: address, starter: starter, screen: screen, monitor: monitor)
        return await connection.run(attached: attached, receive: receive)
    }
}
