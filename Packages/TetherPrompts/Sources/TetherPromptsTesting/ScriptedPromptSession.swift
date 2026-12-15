import CoreGraphics
import Foundation
import Synchronization
import TetherCore

/// A `DeviceSession` whose screen is a list of trees: `uiTree()` returns the current one, and a
/// tap moves to the tree its rule names. Taps are recorded. For tests of code that watches and
/// answers prompts.
public final class ScriptedPromptSession: DeviceSession {
    public let device: DeviceDescriptor
    public let capabilities: DeviceCapabilities = [.touch, .uiTree]

    /// What a tap does: the screen to show next, or nil to stay.
    public typealias TapRule = @Sendable (_ point: CGPoint, _ screen: Int) -> Int?

    private struct State {
        var screens: [UIElement]
        var current: Int
        var taps: [CGPoint] = []
        var reads = 0
        /// Reads that fail before the next success.
        var failures = 0
        /// Screens to step to on successive reads, ahead of the current one.
        var timeline: [Int] = []
    }

    private let state: Mutex<State>
    private let rule: TapRule

    public init(screens: [UIElement], start: Int = 0, platform: DevicePlatform = .iOS, onTap rule: @escaping TapRule = { _, _ in nil }) {
        self.device = DeviceDescriptor(
            id: "SCRIPTED", name: "Scripted", kind: platform == .android ? .emulator : .simulator, platform: platform,
            osVersion: platform == .android ? "15" : "26.3", modelName: platform == .android ? "Test phone" : "iPhone 17",
            state: .booted, backendID: "scripted")
        self.state = Mutex(State(screens: screens, current: start))
        self.rule = rule
    }

    public var taps: [CGPoint] { state.withLock { $0.taps } }
    public var reads: Int { state.withLock { $0.reads } }
    public var currentScreen: Int { state.withLock { $0.current } }

    public func show(_ screen: Int) { state.withLock { $0.current = screen } }
    /// The next `count` reads throw.
    public func failNextReads(_ count: Int) { state.withLock { $0.failures = count } }
    /// Each later read first moves to the next screen of `screens`, then stays on the last.
    public func play(_ screens: [Int]) { state.withLock { $0.timeline = screens } }

    public func uiTree() async throws -> UIElement {
        try state.withLock { state in
            state.reads += 1
            if !state.timeline.isEmpty { state.current = state.timeline.removeFirst() }
            if state.failures > 0 {
                state.failures -= 1
                throw DeviceError.operationFailed("scripted read failure")
            }
            return state.screens[state.current]
        }
    }

    public func tap(at point: CGPoint) async throws {
        let screen = state.withLock { state -> Int in
            state.taps.append(point)
            return state.current
        }
        if let next = rule(point, screen) { show(next) }
    }

    /// A rule that moves to `screen` when the tap lands inside `frame` on screen `from`.
    public static func tapping(_ frame: CGRect, on from: Int, goesTo screen: Int) -> TapRule {
        { point, current in current == from && frame.contains(point) ? screen : nil }
    }
}
