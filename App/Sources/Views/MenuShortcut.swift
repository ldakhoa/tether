import SwiftUI
import TetherCore

/// The keyboard shortcuts of Tether's own menu items, in one place so none is used twice (the
/// tests check them against each other and against the items macOS adds). The inspector's tabs
/// are `InspectorShortcut`.
///
/// Items for one kind of device take the place of another kind's item for the same button and
/// keep its shortcut: on an Android emulator, Recents, Assistant and Power stand where App
/// Switcher, Siri and Lock stand for iPhone and iPad.
enum MenuShortcut: CaseIterable {
    // Device
    case home
    case appSwitcher
    case recents
    case back
    case volumeUp
    case volumeDown
    case siri
    case assistant
    case lock
    case power
    case shake
    case rotateLeft
    case rotateRight
    case screenshot
    case screenshotOtherFrame
    case recording
    case reviewScreen
    case reconnect
    case openInNewWindow
    // Device ▸ Design Tools
    case showGrid
    case showRulers
    case measure
    case magnifier
    case compareWithDesign
    case showDesign
    // Edit
    case copyScreen
    case copyScreenOtherFrame
    case sendClipboard
    case getClipboard
    case filterDevices
    // View
    case zoomIn
    case zoomOut
    case actualSize
    case physicalSize
    case zoomToFit
    case toggleInspector
    case showDeviceCanvas

    var shortcut: KeyboardShortcut {
        switch self {
        case .home: KeyboardShortcut("h", modifiers: [.command, .shift])
        case .appSwitcher, .recents: KeyboardShortcut("h", modifiers: [.command, .shift, .control])
        // ⌘[ is Back in every Mac app that has one.
        case .back: KeyboardShortcut("[", modifiers: .command)
        case .volumeUp: KeyboardShortcut(.upArrow, modifiers: .command)
        case .volumeDown: KeyboardShortcut(.downArrow, modifiers: .command)
        case .siri, .assistant: KeyboardShortcut("h", modifiers: [.command, .option, .shift])
        case .lock, .power: KeyboardShortcut("l", modifiers: .command)
        case .shake: KeyboardShortcut("z", modifiers: [.command, .control])
        case .rotateLeft: KeyboardShortcut(.leftArrow, modifiers: .command)
        case .rotateRight: KeyboardShortcut(.rightArrow, modifiers: .command)
        case .screenshot: KeyboardShortcut("s", modifiers: .command)
        case .screenshotOtherFrame: KeyboardShortcut("s", modifiers: [.command, .option])
        case .recording: KeyboardShortcut("r", modifiers: [.command, .option])
        case .reviewScreen: KeyboardShortcut("a", modifiers: [.command, .shift])
        case .reconnect: KeyboardShortcut("r", modifiers: [.command, .shift])
        case .openInNewWindow: KeyboardShortcut("n", modifiers: [.command, .option])
        case .showGrid: KeyboardShortcut("g", modifiers: [.command, .control])
        case .showRulers: KeyboardShortcut("r", modifiers: [.command, .control])
        case .measure: KeyboardShortcut("m", modifiers: [.command, .control])
        case .magnifier: KeyboardShortcut("l", modifiers: [.command, .control])
        case .compareWithDesign: KeyboardShortcut("o", modifiers: [.command, .control])
        case .showDesign: KeyboardShortcut("h", modifiers: [.command, .control])
        case .copyScreen: KeyboardShortcut("c", modifiers: [.command, .control])
        case .copyScreenOtherFrame: KeyboardShortcut("c", modifiers: [.command, .control, .option])
        // Beside ⌘V and ⌘C, which paste and copy on the device itself.
        case .sendClipboard: KeyboardShortcut("v", modifiers: [.command, .option])
        case .getClipboard: KeyboardShortcut("c", modifiers: [.command, .option])
        case .filterDevices: KeyboardShortcut("f", modifiers: .command)
        case .zoomIn: KeyboardShortcut("=", modifiers: .command)
        case .zoomOut: KeyboardShortcut("-", modifiers: .command)
        case .actualSize: KeyboardShortcut("0", modifiers: .command)
        case .physicalSize: KeyboardShortcut("1", modifiers: .command)
        case .zoomToFit: KeyboardShortcut("9", modifiers: .command)
        case .toggleInspector: InspectorShortcut.toggle
        case .showDeviceCanvas: KeyboardShortcut("c", modifiers: [.command, .shift])
        }
    }

    /// Whether the menus show the item while the key window shows a device on `platform` (nil:
    /// no device).
    func isShown(for platform: DevicePlatform?) -> Bool {
        switch self {
        case .recents, .back, .assistant, .power: platform == .android
        case .appSwitcher, .siri, .lock: platform != .android
        default: true
        }
    }
}

extension View {
    /// Gives the item `shortcut`'s key, or none when `shortcut` is nil.
    func menuShortcut(_ shortcut: MenuShortcut?) -> some View {
        keyboardShortcut(shortcut?.shortcut)
    }
}
