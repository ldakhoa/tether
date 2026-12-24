import CryptoKit
import Foundation
import LocalAuthentication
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

    /// A profile no host uses: the Keychain never holds an item for it.
    private let nobody = "tests-only-000000000000"

    @Test func aPasscodeCanBeKeptAndUsedWithoutTouchID() async throws {
        let plain = InMemoryPasscodeStore()
        let store = MirrorPasscode(standaloneProfile: nobody, plain: plain)
        let phone = DeviceID("00000000-0000-0000-0000-00000000A001"), other = DeviceID("00000000-0000-0000-0000-00000000A002")
        #expect(await store.status(phone) == .missing)
        let code = try #require(Passcode("012345"))
        try await store.save(code, for: phone, name: "Test iPhone", requiringTouchID: false)
        #expect(await store.status(phone) == .savedWithoutTouchID)
        #expect(await store.status(other) == .missing)
        #expect(try await store.load(phone, name: "Test iPhone") == code)
        try await store.forget(phone)
        #expect(await store.status(phone) == .missing)
        #expect(plain.passcode(for: phone) == nil)
        for wrong in ["12345", "12a4"] {
            let value = try #require(Passcode(wrong))
            await #expect(throws: MirrorPasscode.Failure.invalid) {
                try await store.save(value, for: phone, name: "Test iPhone", requiringTouchID: false)
            }
        }
        #expect(plain.saved().isEmpty)
    }

    @Test func aTouchIDPromptThatEndsSaysWhy() {
        #expect(MirrorPasscode.failure(for: .userCancel) == .cancelled)
        #expect(MirrorPasscode.failure(for: .systemCancel) == .cancelled)
        #expect(MirrorPasscode.failure(for: .biometryLockout) == .lockedOut)
        #expect(MirrorPasscode.failure(for: .biometryNotAvailable) == .unavailable)
    }
}
