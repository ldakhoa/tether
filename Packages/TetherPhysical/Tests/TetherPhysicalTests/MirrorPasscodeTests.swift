import CryptoKit
import Foundation
import Testing
import TetherCore
@testable import TetherPhysical

struct MirrorPasscodeRecordTests {
    @Test func sealedRecordRequiresItsKeyAndDevice() throws {
        let key = P256.KeyAgreement.PrivateKey()
        let value = try #require(Passcode("012345"))
        let info = Data("test/device-a".utf8)
        let record = try MirrorPasscode.Record(value, key: key.publicKey, wrappedKey: Data(), info: info)
        let saved = try JSONEncoder().encode(record)
        let restored = try JSONDecoder().decode(MirrorPasscode.Record.self, from: saved)
        #expect(try restored.open(using: key, info: info) == value)
        #expect(throws: (any Error).self) { try restored.open(using: key, info: Data("test/device-b".utf8)) }
        #expect(throws: (any Error).self) { try restored.open(using: P256.KeyAgreement.PrivateKey(), info: info) }
    }
}
