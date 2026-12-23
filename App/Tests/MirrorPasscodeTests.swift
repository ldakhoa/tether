import AppKit
import SwiftUI
import Foundation
import Testing
import TetherCore
import TetherPhysical
@testable import Tether

struct MirrorPasscodeTests {
    @MainActor @Test func controlsFitTheUnlockPopover() throws {
        var draft = MirrorPasscode.Draft()
        draft.enabled = true
        let form = RememberPasscodeControls(draft: .constant(draft))
        let host = NSHostingView(rootView: form.frame(width: 220).padding(16))
        let size = host.fittingSize
        #expect(size.width == 252)
        #expect(size.height > 60)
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

    @Test func onlyNamedLockRequestsOfferTheLocalKeypad() {
        var request = HandoffRequest(deviceID: "a", reason: .deviceLocked, message: "Unlock")
        #expect(request.offersMirrorUnlock(for: "a"))
        #expect(!request.offersMirrorUnlock(for: "b"))
        request.reason = .authentication
        #expect(!request.offersMirrorUnlock(for: "a"))
        request.reason = .deviceLocked
        request.deviceID = nil
        #expect(!request.offersMirrorUnlock(for: "a"))
    }

    @MainActor @Test func rejectedAttemptIsDiscardedAndOnlyTheNextVerifiedCodeIsSaved() async throws {
        var draft = MirrorPasscode.Draft()
        _ = draft.append(1)
        #expect(draft.count == 0)
        draft.enabled = true
        draft.length = 4
        var saved: [Passcode] = []
        for digit in [0, 1, 2] { _ = draft.append(digit) }
        draft.delete()
        _ = draft.append(3)
        let firstAttempt = draft.append(4)
        let first = try #require(firstAttempt)
        #expect(first == Passcode("0134"))
        let rejected = try await MirrorPasscode.rememberAfterUnlock(first, verify: { false }, save: { saved.append($0) })
        #expect(!rejected && saved.isEmpty)
        #expect(draft.count == 0)
        draft.length = 6
        for digit in [0, 1, 2, 3, 4] { _ = draft.append(digit) }
        let secondAttempt = draft.append(5)
        let second = try #require(secondAttempt)
        let accepted = try await MirrorPasscode.rememberAfterUnlock(second, verify: { true }, save: { saved.append($0) })
        #expect(accepted && saved == [second])
        #expect(second == Passcode("012345"))
        _ = draft.append(9)
        draft.enabled = false
        #expect(draft.count == 0)
    }

    @MainActor @Test func unavailableLockStateNeverSaves() async throws {
        let value = try #require(Passcode("0123"))
        do {
            _ = try await MirrorPasscode.rememberAfterUnlock(value) {
                throw CancellationError()
            } save: { _ in Issue.record("Unexpected save") }
            Issue.record("Expected unavailable lock state")
        } catch is CancellationError {}
    }

    @MainActor @Test func nonNumericEntryIsRejectedBeforeSendingAnyKeys() async throws {
        let value = try #require(Passcode("12a4"))
        do {
            try await MirrorPasscode.enter(value) { _ in Issue.record("Unexpected key") }
            Issue.record("Expected a numeric passcode error")
        } catch DeviceError.unsupported {}
    }

    @MainActor @Test func stopsImmediatelyOnFailureOrCancellation() async throws {
        let value = try #require(Passcode("0123"))
        var digits: [Int] = []
        try await MirrorPasscode.enter(value) { digits.append($0) }
        #expect(digits == [0, 1, 2, 3])
        digits = []
        do {
            try await MirrorPasscode.enter(value) { digit in
                if digit == 1 { throw CancellationError() }
                digits.append(digit)
            }
            Issue.record("Expected the input failure to stop entry")
        } catch is CancellationError {}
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
}
