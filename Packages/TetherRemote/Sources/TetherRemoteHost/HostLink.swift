#if os(macOS)
import Foundation
import Synchronization
import TetherRemoteKit

/// The encrypted connection to one client. Encrypting and queueing a message happen under one
/// lock, so messages reach the socket in nonce order whichever thread sends them (the encoder's
/// callback thread, the session's actor).
final class HostLink: Sendable {
    let channel: RemoteChannel
    private let connection: Mutex<RemoteHostConnection>

    init(channel: RemoteChannel, connection: RemoteHostConnection) {
        self.channel = channel
        self.connection = Mutex(connection)
    }

    func receive(_ data: Data) throws -> [HostEvent] {
        try connection.withLock { connection in
            let events = try connection.receive(bytes: data)
            channel.send(connection.takeOutgoing())
            return events
        }
    }

    /// Sends a message; does nothing when the session is not up or closed.
    func send(_ message: HostMessage) {
        connection.withLock { connection in
            do {
                try connection.send(message: message)
            } catch {
                return
            }
            channel.send(connection.takeOutgoing())
        }
    }

    var isEstablished: Bool { connection.withLock { $0.isEstablished() } }

    /// The pairing gate's generation of the code the client paired with, once it has.
    var pairedGeneration: UInt64? { connection.withLock { $0.pairedGeneration() } }
}
#endif
