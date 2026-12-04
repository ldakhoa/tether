import AppKit
import Foundation
@testable import TetherWebInspectorWindows

/// Host actions that only record: nothing reaches the pasteboard, the browser, a panel or the
/// screen.
@MainActor
final class RecordingHostActions: WebInspectorHostActions {
    var copied: [String] = []
    var opened: [URL] = []
    var saved: [FrontEndSaveFile] = []
    var menus: [(NSMenu, NSPoint)] = []
    var beeps = 0

    func copy(_ text: String) { copied.append(text) }
    func open(_ url: URL) { opened.append(url) }
    func save(_ file: FrontEndSaveFile, in window: NSWindow?) { saved.append(file) }
    func showMenu(_ menu: NSMenu, at point: NSPoint, in view: NSView) { menus.append((menu, point)) }
    func beep() { beeps += 1 }
}
