import AppKit
import Foundation

/// How Tether calls the person when a request needs them and Tether is not the active app. Tests
/// use a fake: they must never bounce the Dock icon or play a sound.
@MainActor
protocol UserAttention: AnyObject {
    /// Whether Tether is the active app.
    var isAppActive: Bool { get }
    /// Bounces the Dock icon once. Never activates the app or brings a window forward.
    func bounceDock()
    /// A short system sound.
    func playSound()
}

/// The Dock icon and the system sound.
@MainActor
final class SystemUserAttention: UserAttention {
    init() {}

    var isAppActive: Bool { NSApp?.isActive ?? false }

    func bounceDock() {
        // Informational: one bounce, and the icon does not keep asking.
        NSApp?.requestUserAttention(.informationalRequest)
    }

    func playSound() {
        NSSound(named: "Glass")?.play()
    }
}

/// Does nothing: the demo and the tests.
@MainActor
final class SilentUserAttention: UserAttention {
    init() {}

    var isAppActive: Bool { false }
    func bounceDock() {}
    func playSound() {}
}

/// Calls the person when an approval or a handoff request arrives while Tether is in the
/// background: a Dock bounce, and a sound unless Settings ▸ Agents ▸ Needs You ▸ Play a Sound is
/// off. Does nothing while Tether is the active app: the request is on screen.
@MainActor
final class AttentionRequester {
    private let attention: any UserAttention
    private let defaults: UserDefaults

    init(attention: any UserAttention, defaults: UserDefaults = .standard) {
        self.attention = attention
        self.defaults = defaults
    }

    func requestArrived() {
        guard !attention.isAppActive else { return }
        attention.bounceDock()
        if Preferences.playsSoundForRequests(in: defaults) { attention.playSound() }
    }
}
