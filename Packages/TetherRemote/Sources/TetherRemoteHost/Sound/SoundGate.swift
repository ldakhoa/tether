#if os(macOS)
import Foundation
import Synchronization
import TetherRemoteKit

/// Where a client's sound goes: its connection, or a stand-in in tests.
protocol SoundPacketLink: Sendable {
    /// Bytes handed to the connection that the network has not taken yet.
    var queuedBytes: Int { get }
    func send(_ packet: SoundPacket)
}

extension HostLink: SoundPacketLink {
    var queuedBytes: Int { channel.queuedBytes }

    func send(_ packet: SoundPacket) {
        send(.soundPacket(packet))
    }
}

/// One client's sound on its way out: a few packets at most, sent only while the connection has
/// room, so a busy connection drops sound before it delays a picture.
///
/// A packet goes out only when what the connection still holds is at most `roomBytes`, far below
/// the quarter megabyte at which video starts to wait (`StreamPipeline`), so a frame never queues
/// behind more than one packet of sound. When the connection is backed up, packets wait here; the
/// oldest is dropped once `capacity` wait, and any that would reach the page later than `maxAge`
/// after they were heard is dropped too: the page would only throw it away.
final class SoundGate: Sendable {
    static let capacity = 4
    static let roomBytes = 16 * 1024
    static let maxAge: UInt64 = 200_000

    struct Counts: Equatable, Sendable {
        var sent = 0
        var droppedFull = 0
        var droppedLate = 0
    }

    private let link: any SoundPacketLink
    private let now: @Sendable () -> UInt64
    private let state = Mutex<(queue: [SoundPacket], counts: Counts)>(([], Counts()))

    init(link: any SoundPacketLink, now: @escaping @Sendable () -> UInt64 = { RemoteClock.nowMicros() }) {
        self.link = link
        self.now = now
    }

    var counts: Counts { state.withLock { $0.counts } }
    var waiting: Int { state.withLock { $0.queue.count } }

    /// Queues a packet and sends what the connection has room for.
    func offer(_ packet: SoundPacket) {
        state.withLock { state in
            state.queue.append(packet)
            if state.queue.count > Self.capacity {
                state.queue.removeFirst(state.queue.count - Self.capacity)
                state.counts.droppedFull += 1
            }
        }
        pump()
    }

    /// Sends waiting packets while the connection has room, oldest first, dropping the stale.
    func pump() {
        // Under the lock, so two threads offering at once keep the packets in order.
        state.withLock { state in
            let now = self.now()
            while let first = state.queue.first {
                if now > first.captureTimeUs && now - first.captureTimeUs > Self.maxAge {
                    state.queue.removeFirst()
                    state.counts.droppedLate += 1
                    continue
                }
                guard link.queuedBytes <= Self.roomBytes else { return }
                state.queue.removeFirst()
                state.counts.sent += 1
                link.send(first)
            }
        }
    }

    /// Forgets what waits, when the client stops listening.
    func clear() {
        state.withLock { $0.queue.removeAll() }
    }
}
#endif
