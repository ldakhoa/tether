import CoreGraphics
import Foundation
import TetherRemoteHost

/// One made-up Safari page, so the Web Views tab and its element picker can be tried without a
/// simulator. It answers in the words of the real tools.
enum DemoWebViews {
    private struct Element {
        var tag: String
        var selector: String
        var text: String
        var frame: CGRect
    }

    private static let page = "PID:100/1"

    /// The page's elements across a screen `width` points wide.
    private static func elements(width: CGFloat) -> [Element] {
        [
            Element(tag: "h1", selector: "#title", text: "Example Domain", frame: CGRect(x: 24, y: 120, width: width - 48, height: 40)),
            Element(
                tag: "p", selector: "main > p", text: "This domain is for use in examples.",
                frame: CGRect(x: 24, y: 176, width: width - 48, height: 60)),
            Element(tag: "a", selector: "main > a", text: "More information", frame: CGRect(x: 24, y: 256, width: 160, height: 28)),
        ]
    }

    static func listing(device: String) -> RemoteToolOutput {
        RemoteToolOutput(
            text: """
                1 inspectable web view on \(device). Pass an id as page to the other web tools.

                Safari (com.apple.mobilesafari), frontmost:
                - \(page): page "Example Domain" https://example.com/
                """)
    }

    static func inspect(_ arguments: [String: Any], device: String, screen: CGSize) throws -> RemoteToolOutput {
        let all = elements(width: screen.width)
        let found: Element
        let how: String
        var selectorLine = ""
        if let x = (arguments["x"] as? NSNumber)?.doubleValue, let y = (arguments["y"] as? NSNumber)?.doubleValue {
            guard let element = all.last(where: { $0.frame.contains(CGPoint(x: x, y: y)) }) else {
                throw RemoteToolRefusal("No element of the web view is at that point on \(device).")
            }
            found = element
            how = "the element at x \(Int(x)), y \(Int(y))"
            selectorLine = "\nselector: \(element.selector)"
        } else {
            let selector = arguments["selector"] as? String ?? ""
            guard let element = all.first(where: { $0.selector == selector || $0.tag == selector }) else {
                throw RemoteToolRefusal("No element matches \"\(selector)\" in the page.")
            }
            found = element
            how = "the first match for \"\(selector)\""
        }
        let frame = found.frame
        let rect = "x \(Int(frame.minX)), y \(Int(frame.minY)), width \(Int(frame.width)), height \(Int(frame.height))"
        return RemoteToolOutput(
            text: """
                <\(found.tag)> on \(page) (Safari, "Example Domain", https://example.com/) on \(device), \(how).\(selectorLine)
                matches: 1
                text: \(found.text)
                in view: yes
                element on the screen (points): \(rect)
                tap_point: x \(Int(frame.midX)), y \(Int(frame.midY)) (in the device's points).
                """)
    }
}
