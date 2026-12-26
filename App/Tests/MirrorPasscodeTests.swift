import AppKit
import SwiftUI
import Foundation
import Testing
import TetherCore
import TetherPhysical
import TetherTheme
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

    /// The Unlock button sits on the device's screen, which is drawn dark in a light window too.
    @MainActor @Test(arguments: [ColorScheme.light, .dark]) func theKeysStandOutFromTheWindowsAppearance(scheme: ColorScheme) throws {
        let colors = try Self.colors(of: PasscodeKeys { _ in }, height: 200, scheme: scheme, name: "unlock-keys")
        let levels = colors.map(\.brightnessComponent)
        // The digits: dark on a light window, light on a dark one.
        if scheme == .dark { #expect(try #require(levels.max()) > 0.7) } else { #expect(try #require(levels.min()) < 0.3) }
    }

    /// The Mac's accent colour would clash with the theme's on the Unlock button.
    @MainActor @Test(arguments: [ColorScheme.light, .dark]) func theChosenEntryHasNoColourOfItsOwn(scheme: ColorScheme) throws {
        let picker = CapsulePicker("Enter with", selection: .constant(1), options: [(0, "Keypad"), (1, "Keyboard")])
        let colors = try Self.colors(of: picker, height: 60, scheme: scheme, name: "unlock-entry")
        #expect(try #require(colors.map(\.saturationComponent).max()) < 0.1)
        let levels = colors.map(\.brightnessComponent)
        if scheme == .dark { #expect(try #require(levels.max()) > 0.7) } else { #expect(try #require(levels.min()) < 0.3) }
    }

    /// Every pixel of a view in the Unlock popover, opened from the dark screen of a device.
    @MainActor private static func colors(
        of view: some View, height: CGFloat, scheme: ColorScheme, name: String
    ) throws -> [NSColor] {
        let size = CGSize(width: 252, height: height)
        let appearance = try #require(NSAppearance(named: scheme == .dark ? .darkAqua : .aqua))
        let root = view
            .padding(16)
            .windowColorScheme()
            .environment(\.colorScheme, .dark)
            .tetherTheme(ThemeStore(storage: InMemoryThemeStorage()), tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
            .background(scheme == .dark ? Color.black : .white)
        let host = NSHostingView(rootView: root)
        host.frame = CGRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = appearance
        window.contentView = host
        defer { window.contentView = nil }
        host.layoutSubtreeIfNeeded()
        let bitmap = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        appearance.performAsCurrentDrawingAppearance { host.cacheDisplay(in: host.bounds, to: bitmap) }
        if let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"] {
            let data = try #require(bitmap.representation(using: .png, properties: [:]))
            try data.write(to: URL(filePath: folder).appending(path: "\(name)-\(scheme == .dark ? "dark" : "light").png"))
        }
        return (0..<bitmap.pixelsHigh).flatMap { y in
            (0..<bitmap.pixelsWide).compactMap { x in bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) }
        }
    }

    @MainActor @Test func aCodeOfAnyLengthIsCompleteWithReturn() {
        var draft = MirrorPasscode.Draft()
        draft.length = nil
        #expect(draft.submit() == nil)
        draft.enabled = true
        #expect(draft.submit() == nil)
        for digit in 0...8 {
            let early = draft.append(digit)
            #expect(early == nil)
        }
        #expect(draft.count == 9)
        #expect(draft.submit() == Passcode("012345678"))
        #expect(draft.count == 0)
        // The device takes one of a known length by itself.
        draft.length = 6
        _ = draft.append(1)
        #expect(draft.submit() == nil && draft.count == 1)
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
