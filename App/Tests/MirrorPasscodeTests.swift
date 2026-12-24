import AppKit
import SwiftUI
import Foundation
import Testing
import TetherCore
import TetherPhysical
@testable import Tether

struct MirrorPasscodeTests {
    @MainActor @Test(arguments: [true, false]) func controlsFitTheUnlockPopover(requiresTouchID: Bool) throws {
        var draft = MirrorPasscode.Draft()
        draft.enabled = true
        draft.requiresTouchID = requiresTouchID
        let form = RememberPasscodeControls(draft: .constant(draft))
        let host = NSHostingView(rootView: form.frame(width: 220).padding(16))
        let size = host.fittingSize
        #expect(size.width == 252)
        #expect(size.height > 80)
        host.frame = CGRect(origin: .zero, size: size)
        host.layoutSubtreeIfNeeded()
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        #expect(data.count > 1000)
        if let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"] {
            let name = requiresTouchID ? "remember-passcode.png" : "remember-passcode-without-touch-id.png"
            try data.write(to: URL(filePath: folder).appending(path: name))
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

    @MainActor @Test func digitsClickedWhileOthersAreSentAreNotLost() async throws {
        let keys = LockScreenKeys()
        var sent: [[LockScreenKeys.Input]] = []
        // The first key takes a while, as over Wi-Fi; the person clicks on.
        let gate = AsyncStream<Void>.makeStream()
        func click(_ input: LockScreenKeys.Input) {
            keys.press(input) { inputs in
                if sent.isEmpty { for await _ in gate.stream { break } }
                sent.append(inputs)
            }
        }
        click(.digit(0))
        await Task.yield()
        for digit in 1...5 { click(.digit(digit)) }
        gate.continuation.yield()
        await keys.finish()
        #expect(sent.flatMap { $0 } == (0...5).map { .digit($0) })
        #expect(!keys.failed)
        click(.delete)
        await keys.finish()
        #expect(sent.last == [.delete])
    }

    @MainActor @Test func whileSomebodyElseTypesTheNextKeyBeginsAgain() async throws {
        let keys = LockScreenKeys()
        for digit in 0...2 {
            keys.press(.digit(digit)) { _ in throw DeviceUnlockError("Someone else is typing.", isBusy: true) }
        }
        await keys.finish()
        #expect(!keys.failed)
        #expect(keys.refusal == "Someone else is typing.")
        var sent: [[LockScreenKeys.Input]] = []
        for digit in 3...4 { keys.press(.digit(digit)) { sent.append($0) } }
        #expect(keys.refusal == nil)
        await keys.finish()
        #expect(sent.flatMap { $0 } == [.showKeypad, .clear, .digit(3), .digit(4)])
    }

    @MainActor @Test func aFailedKeyStopsTheOnesBehindIt() async throws {
        let keys = LockScreenKeys()
        var attempts = 0
        for digit in 0...3 {
            keys.press(.digit(digit)) { _ in
                attempts += 1
                throw DeviceError.operationFailed("closed")
            }
        }
        await keys.finish()
        #expect(keys.failed && attempts == 1)
        keys.press(.digit(4)) { _ in Issue.record("Unexpected key") }
        await keys.finish()
    }
}
