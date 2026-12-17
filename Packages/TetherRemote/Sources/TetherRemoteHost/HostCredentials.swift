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

    func loadClients() throws -> [PairedClient] {
        try store.codable([PairedClient].self, for: Self.clientsAccount) ?? []
    }

    func saveClients(_ clients: [PairedClient]) throws {
        try store.setCodable(clients, for: Self.clientsAccount)
    }
}
#endif
