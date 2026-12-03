import Foundation
import Synchronization

/// A Mac this device has paired with.
public struct PairedMac: Identifiable, Hashable, Sendable, Codable {
    /// The Mac's stable identifier (its Bonjour TXT `id`).
    public let id: String
    public var name: String
    /// The Mac's long-term public key; a connection to any other key is refused.
    public let publicKey: Data
    public let pairedAt: Date

    public init(id: String, name: String, publicKey: Data, pairedAt: Date) {
        self.id = id
        self.name = name
        self.publicKey = publicKey
        self.pairedAt = pairedAt
    }

    /// The same short rendering of the key the Mac shows.
    public var fingerprint: String { remoteFingerprint(publicKey: publicKey) }

    var pairedHost: PairedHost { PairedHost(hostId: id, hostName: name, hostPublicKey: publicKey) }
}

/// This device's identity and the Macs it trusts, in a secure store (the Keychain in the app).
public final class ClientCredentials: Sendable {
    /// The service the iOS app uses for its Keychain items.
    public static let keychainService = "dev.tether.Tether.ios.remote"
    static let identityAccount = "client-identity"
    static let macsAccount = "paired-macs"

    private struct StoredIdentity: Codable {
        var clientID: String
        var privateKey: Data
        var publicKey: Data
    }

    public let clientID: String
    /// The name the Mac lists this device under.
    public let deviceName: String
    let identity: RemoteKeyPair
    private let store: any RemoteSecureStore
    private let macs: Mutex<[PairedMac]>
    private let updates: Fanout<[PairedMac]>

    /// Loads the identity, making and saving one on first use.
    public init(store: any RemoteSecureStore, deviceName: String) throws {
        self.store = store
        self.deviceName = deviceName
        if let stored = try store.codable(StoredIdentity.self, for: Self.identityAccount) {
            clientID = stored.clientID
            identity = RemoteKeyPair(privateKey: stored.privateKey, publicKey: stored.publicKey)
        } else {
            let keys = remoteGenerateKeypair()
            let id = remoteRandomId()
            try store.setCodable(StoredIdentity(clientID: id, privateKey: keys.privateKey, publicKey: keys.publicKey), for: Self.identityAccount)
            clientID = id
            identity = keys
        }
        let macs = try store.codable([PairedMac].self, for: Self.macsAccount) ?? []
        self.macs = Mutex(macs)
        self.updates = Fanout(initial: macs)
    }

    /// This device's key fingerprint, which the Mac shows next to the device's name.
    public var fingerprint: String { remoteFingerprint(publicKey: identity.publicKey) }

    var config: ClientConfig {
        ClientConfig(clientId: clientID, clientName: deviceName, identity: identity, versions: remoteProtocolVersions())
    }

    public var pairedMacs: [PairedMac] { macs.withLock { $0 } }

    /// The paired Macs now, then every change.
    public func pairedMacUpdates() -> AsyncStream<[PairedMac]> { updates.stream() }

    public func pairedMac(id: String) -> PairedMac? { macs.withLock { $0.first { $0.id == id } } }

    func remember(_ host: PairedHost) throws {
        let mac = PairedMac(id: host.hostId, name: host.hostName, publicKey: host.hostPublicKey, pairedAt: Date())
        try update { macs in
            macs.removeAll { $0.id == mac.id }
            macs.append(mac)
        }
    }

    /// Updates the name a Mac is listed under after it was renamed.
    func rename(_ id: String, to name: String) throws {
        guard pairedMac(id: id)?.name != name else { return }
        try update { macs in
            if let index = macs.firstIndex(where: { $0.id == id }) { macs[index].name = name }
        }
    }

    /// Forgets a Mac. Pairing again needs a new code from it.
    public func forget(_ id: String) throws {
        try update { $0.removeAll { $0.id == id } }
    }

    private func update(_ change: (inout [PairedMac]) -> Void) throws {
        let macs = try self.macs.withLock { macs in
            var next = macs
            change(&next)
            try store.setCodable(next, for: Self.macsAccount)
            macs = next
            return next
        }
        updates.send(macs)
    }
}
