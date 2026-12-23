import AppKit
import CryptoKit
import SwiftUI
import Foundation
import Testing
import TetherCore
@testable import Tether

struct MirrorPasscodeTests {
    @MainActor @Test func formFitsTheUnlockPopover() throws {
        let form = RememberPasscodeForm(busy: false, save: { _ in }, cancel: {})
        let host = NSHostingView(rootView: form.frame(width: 220).padding(16))
        let size = host.fittingSize
        #expect(size.width == 252)
        #expect(size.height > 100)
        host.frame = CGRect(origin: .zero, size: size)
        host.layoutSubtreeIfNeeded()
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        #expect(data.count > 1000)
        if let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"] {
            try data.write(to: URL(filePath: folder).appending(path: "remember-passcode.png"))
        }
    }

    @Test func requiresMatchingNumericEntries() {
        #expect(MirrorPasscode.validated("0123", confirmation: "0123") != nil)
        #expect(MirrorPasscode.validated("0123", confirmation: "0124") == nil)
        #expect(MirrorPasscode.validated("１２３４", confirmation: "１２３４") == nil)
        #expect(MirrorPasscode.validated("", confirmation: "") == nil)
    }

    @MainActor @Test func stopsImmediatelyOnFailureOrCancellation() async throws {
        let value = try #require(Passcode("0123"))
        var digits: [Int] = []
        try await MirrorPasscode.enter(value) { digits.append($0) }
        #expect(digits == [0, 1, 2, 3])
        digits = []
        do {
            try await MirrorPasscode.enter(value) { digit in
                if digit == 1 { throw MirrorPasscode.Failure.unavailable }
                digits.append(digit)
            }
            Issue.record("Expected the input failure to stop entry")
        } catch MirrorPasscode.Failure.unavailable {}
        #expect(digits == [0])
        let task = Task { @MainActor in
            try await MirrorPasscode.enter(value) { digits.append($0) }
        }
        task.cancel()
        do {
            try await task.value
            Issue.record("Expected cancellation before the first key")
        } catch is CancellationError {}
        #expect(digits == [0])
    }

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
