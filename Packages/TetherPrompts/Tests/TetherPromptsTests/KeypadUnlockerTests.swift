import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherPrompts

/// Made-up trees in the shape of an iPhone's Lock Screen and passcode keypad (not captured: a
/// simulator has no passcode).
private enum LockTrees {
    static let screen = Trees.screen

    static func lockScreen() -> UIElement {
        UIElement(role: "Application", label: "SpringBoard", frame: screen, children: [
            UIElement(role: "StaticText", label: "9:41", frame: CGRect(x: 120, y: 140, width: 160, height: 90)),
            UIElement(role: "StaticText", label: "Swipe up to open", frame: CGRect(x: 140, y: 820, width: 120, height: 20)),
        ])
    }

    /// The keypad's key for `digit`: three columns, 0 below 8.
    static func keyFrame(_ digit: Int) -> CGRect {
        let index = digit == 0 ? 10 : digit - 1
        return CGRect(x: 60 + CGFloat(index % 3) * 100, y: 300 + CGFloat(index / 3) * 90, width: 80, height: 80)
    }

    static func keys() -> [UIElement] {
        let letters = ["", "ABC", "DEF", "GHI", "JKL", "MNO", "PQRS", "TUV", "WXYZ"]
        return (0...9).map { digit in
            let label = digit == 0 ? "0" : digit == 1 ? "1" : "\(digit) \(letters[digit - 1])"
            return UIElement(role: "Button", label: label, frame: keyFrame(digit))
        }
    }

    static func keypad() -> UIElement {
        UIElement(role: "Application", label: "SpringBoard", frame: screen, children: [
            UIElement(role: "StaticText", label: "Enter Passcode", frame: CGRect(x: 130, y: 200, width: 140, height: 24)),
        ] + keys())
    }

    static func home() -> UIElement {
        UIElement(role: "Application", label: "SpringBoard", frame: screen, children: [
            UIElement(role: "Icon", label: "Settings", frame: CGRect(x: 30, y: 80, width: 64, height: 64)),
        ])
    }

    /// A phone app's dial pad: the same keys, no passcode text.
    static func dialPad() -> UIElement {
        UIElement(role: "Application", label: "Phone", frame: screen, children: [
            UIElement(role: "TextField", label: "Number", frame: CGRect(x: 40, y: 200, width: 320, height: 40)),
        ] + keys())
    }
}

/// An iPhone behind its lock: Home shows the Lock Screen, a swipe up the keypad, taps on the
/// keypad enter digits and the right four unlock it.
private final class LockedPhone: DeviceSession {
    let device = DeviceDescriptor(
        id: "PHONE", name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "26.3",
        modelName: "iPhone 17", modelIdentifier: nil, state: .booted, backendID: "scripted")
    let capabilities: DeviceCapabilities = [.touch, .uiTree]

    enum Screen { case lock, keypad, home, dialPad }

    struct State {
        var screen: Screen
        var entered = ""
        var taps: [CGPoint] = []
        var typed: [String] = []
        var homePresses = 0
        var swipes = 0
    }

    let state: Mutex<State>
    let passcode: String

    init(screen: Screen = .lock, passcode: String = "2580") {
        state = Mutex(State(screen: screen))
        self.passcode = passcode
    }

    var taps: [CGPoint] { state.withLock { $0.taps } }
    var typed: [String] { state.withLock { $0.typed } }
    var screen: Screen { state.withLock { $0.screen } }

    func uiTree() async throws -> UIElement {
        switch screen {
        case .lock: LockTrees.lockScreen()
        case .keypad: LockTrees.keypad()
        case .home: LockTrees.home()
        case .dialPad: LockTrees.dialPad()
        }
    }

    func pressButton(_ button: HardwareButton) async throws {
        state.withLock { $0.homePresses += 1 }
    }

    func swipe(from start: CGPoint, to end: CGPoint, duration: Duration) async throws {
        state.withLock { state in
            state.swipes += 1
            if state.screen == .lock, end.y < start.y { state.screen = .keypad }
        }
    }

    func tap(at point: CGPoint) async throws {
        state.withLock { state in
            state.taps.append(point)
            guard state.screen == .keypad || state.screen == .dialPad,
                  let digit = (0...9).first(where: { LockTrees.keyFrame($0).contains(point) })
            else { return }
            state.entered += "\(digit)"
            guard state.screen == .keypad, state.entered.count == passcode.count else { return }
            state.screen = state.entered == passcode ? .home : .keypad
            state.entered = ""
        }
    }

    func typeText(_ text: String) async throws {
        state.withLock { $0.typed.append(text) }
    }
}

struct KeypadUnlockerTests {
    private func unlocker(_ phone: LockedPhone) -> KeypadUnlocker {
        KeypadUnlocker(session: phone) { _ in }
    }

    private func entry(_ phone: LockedPhone) -> PasscodeEntry {
        PasscodeEntry(unlocker: unlocker(phone), settleTimeout: .milliseconds(200), checkInterval: .milliseconds(10))
    }

    @Test func readsTheLockScreenAndTheKeypad() async throws {
        #expect(try await unlocker(LockedPhone(screen: .lock)).isLocked() == true)
        #expect(try await unlocker(LockedPhone(screen: .keypad)).isLocked() == true)
        #expect(try await unlocker(LockedPhone(screen: .home)).isLocked() == false)
        #expect(KeypadUnlocker.keypadKeys(in: LockTrees.keypad()).count == 10)
    }

    @Test func tapsTheDigitsOnTheKeypad() async throws {
        let phone = LockedPhone()
        #expect(await entry(phone).unlock(with: try #require(Passcode("2580"))) == .accepted)
        #expect(phone.screen == .home)
        let expected = [2, 5, 8, 0].map { CGPoint(x: LockTrees.keyFrame($0).midX, y: LockTrees.keyFrame($0).midY) }
        #expect(phone.taps == expected)
        #expect(phone.typed.isEmpty)
    }

    @Test func aWrongPasscodeIsEnteredOnce() async throws {
        let phone = LockedPhone()
        #expect(await entry(phone).unlock(with: try #require(Passcode("1111"))) == .rejected)
        #expect(phone.taps.count == 4)
    }

    @Test func aDialPadIsNotThePasscodeEntry() async throws {
        let phone = LockedPhone(screen: .dialPad)
        let unlocker = unlocker(phone)
        #expect(try await unlocker.isShowingPasscodeEntry() == false)
        #expect(await entry(phone).answerPrompt(with: try #require(Passcode("2580"))) == .noEntry)
        await #expect(throws: DeviceError.self) { try await unlocker.type(try #require(Passcode("2580"))) }
        #expect(phone.taps.isEmpty)
        #expect(phone.typed.isEmpty)
    }

    @Test func nothingIsTypedOnAnUnlockedPhone() async throws {
        let phone = LockedPhone(screen: .home)
        #expect(await entry(phone).unlock(with: try #require(Passcode("2580"))) == .notLocked)
        #expect(phone.taps.isEmpty)
        #expect(phone.typed.isEmpty)
    }
}
