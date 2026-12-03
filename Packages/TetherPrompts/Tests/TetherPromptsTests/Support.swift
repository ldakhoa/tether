import CoreGraphics
import Foundation
import Testing
import TetherCore
@testable import TetherPrompts

enum Trees {
    /// A tree the live check captured from a simulator (`Fixtures/live/<name>.json`).
    static func captured(_ name: String) throws -> UIElement {
        let url = try #require(Bundle.module.url(forResource: name, withExtension: "json", subdirectory: "Fixtures/live"))
        return try JSONDecoder().decode(UIElement.self, from: Data(contentsOf: url))
    }

    static let screen = CGRect(x: 0, y: 0, width: 402, height: 874)

    static func statusBar() -> [UIElement] {
        [
            UIElement(role: "StaticText", label: "9:41 AM", frame: CGRect(x: 55, y: 22, width: 37, height: 20)),
            UIElement(role: "GenericElement", label: "Dynamic Island, Empty", frame: CGRect(x: 138, y: 14, width: 125, height: 37)),
        ]
    }

    /// A made-up tree in the shape SpringBoard's alerts have on an iPhone 17 simulator (texts
    /// 260 pt wide at x 71, buttons 48 pt tall at x 57). Not captured: for prompts a simulator
    /// cannot raise.
    static func systemAlert(_ texts: [String], buttons: [String], pair: Bool? = nil, extra: [UIElement] = [], appLabel: String? = nil) -> UIElement {
        var children: [UIElement] = []
        var y: CGFloat = 380
        for text in texts {
            children.append(UIElement(role: "StaticText", label: text, frame: CGRect(x: 71, y: y, width: 260, height: 40)))
            y += 48
        }
        children += extra
        y += 12
        let sideBySide = pair ?? (buttons.count == 2)
        for (index, label) in buttons.enumerated() {
            if sideBySide {
                children.append(UIElement(role: "Button", label: label, frame: CGRect(x: 57 + CGFloat(index) * 148, y: y, width: 140, height: 48)))
            } else {
                children.append(UIElement(role: "Button", label: label, frame: CGRect(x: 57, y: y + CGFloat(index) * 56, width: 288, height: 48)))
            }
        }
        return UIElement(role: "Application", label: appLabel, frame: screen, children: children + statusBar())
    }
}
