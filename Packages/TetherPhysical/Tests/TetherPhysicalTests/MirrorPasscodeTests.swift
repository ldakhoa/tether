import CryptoKit
import Foundation
import LocalAuthentication
import Synchronization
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
        // Whoever may only use one behind Touch ID does not get it, whatever they were told before.
        await #expect(throws: MirrorPasscode.Failure.needsPermission) {
            _ = try await store.load(phone, name: "Test iPhone", allowingWithoutTouchID: false)
        }
        let forgotten = Mutex<[DeviceID]>([])
        await store.setOnForgotten { id in forgotten.withLock { $0.append(id) } }
        try await store.forget(phone)
        #expect(await store.status(phone) == .missing)
        #expect(plain.passcode(for: phone) == nil)
        #expect(forgotten.withLock { $0 } == [phone])
        for wrong in ["pässword", String(repeating: "4", count: 129)] {
            let value = try #require(Passcode(wrong))
            await #expect(throws: MirrorPasscode.Failure.invalid) {
                try await store.save(value, for: phone, name: "Test iPhone", requiringTouchID: false)
            }
        }
        #expect(plain.saved().isEmpty)
    }

    @Test func aNewPasscodeTakesTheOldOnesPlace() async throws {
        let store = MirrorPasscode(standaloneProfile: nobody, plain: InMemoryPasscodeStore())
        let phone = DeviceID("00000000-0000-0000-0000-00000000A001")
        let forgotten = Mutex(0)
        await store.setOnForgotten { _ in forgotten.withLock { $0 += 1 } }
        // The same one again takes no one's place.
        for (text, times) in [("012345", 1), ("012345", 1), ("0246", 2), ("0123456789", 3), ("Lake side-7!", 4)] {
            let code = try #require(Passcode(text))
            try await store.save(code, for: phone, name: "Test iPhone", requiringTouchID: false)
            #expect(try await store.load(phone, name: "Test iPhone") == code)
            #expect(forgotten.withLock { $0 } == times)
        }
    }

    @Test func whatAnotherCopyLearnedCountsAndIsPassedOn() async throws {
        let store = MirrorPasscode(standaloneProfile: nobody, plain: InMemoryPasscodeStore())
        let phone = DeviceID("00000000-0000-0000-0000-00000000A001")
        let failed = Mutex<[DeviceID]>([])
        await store.setOnDoubtful { id in failed.withLock { $0.append(id) } }
        // Nothing is kept here: nothing to doubt.
        await store.distrust(phone)
        #expect(await !store.isDoubtful(phone))
        try await store.save(try #require(Passcode("012345")), for: phone, name: "Test iPhone", requiringTouchID: false)
        await store.distrust(phone)
        #expect(await !store.beginTry(phone, isPersonAsking: false))
        #expect(await store.beginTry(phone, isPersonAsking: true))
        await store.endTry(phone, .unlocked)
        #expect(await store.beginTry(phone, isPersonAsking: false))
        #expect(failed.withLock { $0.isEmpty })
        await store.endTry(phone, .unconfirmed)
        #expect(failed.withLock { $0 } == [phone])
    }

    @Test func aPasscodeStaysDoubtfulUntilItWorksOrIsReplaced() async throws {
        let store = MirrorPasscode(standaloneProfile: nobody, plain: InMemoryPasscodeStore())
        let phone = DeviceID("00000000-0000-0000-0000-00000000A001"), other = DeviceID("00000000-0000-0000-0000-00000000A002")
        let code = try #require(Passcode("012345"))
        #expect(await store.beginTry(phone, isPersonAsking: false))
        #expect(await store.isDoubtful(phone))
        #expect(await !store.isDoubtful(other))
        // Being sent: no agent sends it as well, and only the person at the Mac may.
        #expect(await !store.beginTry(phone, isPersonAsking: false))
        #expect(await store.beginTry(phone, isPersonAsking: true))
        // The agent gave up before its first key. That says nothing about the person's try.
        await store.endTry(phone, .notSent)
        #expect(await !store.beginTry(phone, isPersonAsking: false))
        await store.endTry(phone, .unconfirmed)
        #expect(await !store.beginTry(phone, isPersonAsking: false))
        await store.trust(phone)
        #expect(await store.beginTry(phone, isPersonAsking: false))
        await store.endTry(phone, .unlocked)
        #expect(await !store.isDoubtful(phone))
        // Saved anew or forgotten, nothing is held against it.
        for replaces in [true, false] {
            #expect(await store.beginTry(phone, isPersonAsking: false))
            await store.endTry(phone, .unconfirmed)
            #expect(await store.isDoubtful(phone))
            if replaces {
                try await store.save(code, for: phone, name: "Test iPhone", requiringTouchID: false)
            } else {
                try await store.forget(phone)
            }
            #expect(await !store.isDoubtful(phone))
        }
    }

    @Test func theTouchIDPromptSaysWhoAsks() {
        #expect(MirrorPasscode.reason(name: "Test iPhone", client: nil) == "Unlock Test iPhone with its saved passcode.")
        #expect(MirrorPasscode.reason(name: "Test iPhone", client: "Test\nBrowser")
            == "Unlock Test iPhone with its saved passcode, asked for by “TestBrowser”.")
        // A client names itself: a long name does not push the rest out of the prompt.
        #expect(MirrorPasscode.reason(name: "Test iPhone", client: String(repeating: "a", count: 400)).count < 110)
    }

    @Test func aTouchIDPromptThatEndsSaysWhy() {
        #expect(MirrorPasscode.failure(for: .userCancel) == .cancelled)
        #expect(MirrorPasscode.failure(for: .systemCancel) == .cancelled)
        #expect(MirrorPasscode.failure(for: .biometryLockout) == .lockedOut)
        #expect(MirrorPasscode.failure(for: .biometryNotAvailable) == .unavailable)
    }
}
