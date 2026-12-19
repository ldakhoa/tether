#if os(macOS)
import Foundation
import TetherRemoteKit

/// A phone or tablet allowed to control this Mac.
public struct PairedClient: Identifiable, Hashable, Sendable, Codable {
    /// The client's stable identifier, chosen by the client when it paired.
    public let id: String
    /// The name the device gave when it paired, e.g. "iPhone".
    public var name: String
    /// The client's long-term public key. Only a device holding the matching private key can
    /// connect as this client.
    public let publicKey: Data
    public let pairedAt: Date
    public var lastConnectedAt: Date?
    /// The fleet member the pairing was made for, when a hub asked for it. Every pairing of one
    /// member is one person to `DeviceSessions`; a pairing made at the Mac is a person of its own.
    /// A member's pairing is never stored: it lasts only while the server that made it runs, and
    /// until the Mac leaves the hub or the hub's roster no longer lists the member
    /// (`RemoteControlServer.forgetMemberPairings(notIn:)`).
    public var member: FleetMember?

    public init(
        id: String, name: String, publicKey: Data, pairedAt: Date, lastConnectedAt: Date? = nil, member: FleetMember? = nil
    ) {
        self.id = id
        self.name = name
        self.publicKey = publicKey
        self.pairedAt = pairedAt
        self.lastConnectedAt = lastConnectedAt
        self.member = member
    }

    /// A short rendering of the public key, the same one the client shows, so a person can match
    /// the two.
    public var fingerprint: String { remoteFingerprint(publicKey: publicKey) }

    var trusted: TrustedClient { TrustedClient(clientId: id, clientName: name, publicKey: publicKey) }
}

/// A member of a fleet hub, as the hub names them when it asks for a pairing. The Mac trusts the
/// hub about who its members are.
public struct FleetMember: Hashable, Sendable, Codable {
    /// The hub's stable identifier for the member. Not a secret.
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

/// This Mac's identity and the clients it trusts, kept in a secure store: the Keychain, or files
/// only the person can read in a build signed ad hoc.
struct HostCredentials: Sendable {
    static let identityAccount = "host-identity"
    static let clientsAccount = "paired-clients"

    private struct StoredIdentity: Codable {
        var hostID: String
        var privateKey: Data
        var publicKey: Data
    }

    let hostID: String
    let identity: RemoteKeyPair
    let store: any RemoteSecureStore

    /// Loads the identity, making and saving one on first use.
    init(store: any RemoteSecureStore) throws {
        self.store = store
        if let stored = try store.codable(StoredIdentity.self, for: Self.identityAccount) {
            hostID = stored.hostID
            identity = RemoteKeyPair(privateKey: stored.privateKey, publicKey: stored.publicKey)
        } else {
            let keys = remoteGenerateKeypair()
            let id = remoteRandomId()
            try store.setCodable(StoredIdentity(hostID: id, privateKey: keys.privateKey, publicKey: keys.publicKey), for: Self.identityAccount)
            hostID = id
            identity = keys
        }
    }

    /// The pairings made at this Mac. A fleet member's pairing that an earlier version stored is
    /// dropped, and the store rewritten without it.
    func loadClients() throws -> [PairedClient] {
        let stored = try store.codable([PairedClient].self, for: Self.clientsAccount) ?? []
        let kept = stored.filter { $0.member == nil }
        if kept.count != stored.count { try? saveClients(kept) }
        return kept
    }

    /// Stores the pairings made at this Mac and leaves out those made for fleet members. A
    /// member's pairing belongs to the hub link that asked for it: a later run of the same store
    /// may not be joined to that hub, or to any, and must not let its browser in.
    func saveClients(_ clients: [PairedClient]) throws {
        try store.setCodable(clients.filter { $0.member == nil }, for: Self.clientsAccount)
    }
}
#endif
