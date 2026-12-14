// Mac-side helpers for record.sh, compiled once per run. They read and press Tether's own
// controls through Accessibility (AXPress, AXValue), never with mouse or keyboard events, so a
// film can be made on a Mac someone is using. The process that runs them needs Accessibility
// permission (System Settings ▸ Privacy & Security ▸ Accessibility).
//
//   film-helper windows <pid>
//       One line per window of process <pid> that is on screen: its window number, the bounds in
//       points as x y width height, and its title.
//
//   film-helper dump <pid> [<window title>]
//       Prints the Accessibility tree of the process's windows (or of the windows whose title
//       contains <window title>): role, subrole, title, description, identifier and value.
//
//   film-helper press <pid> <window title> <role> <name> [--within <seconds>]
//       Waits (default 10 s) for an element with that role (AXButton, AXRadioButton, AXCheckBox,
//       AXMenuItem, AXCell, ...) whose title, description or identifier is <name>, in a window
//       whose title contains <window title> ("" for any), and presses it (AXPress; a row or cell
//       is selected instead). Exits 1 when it never appears.
//
//   film-helper slide <pid> <window title> <name> <from> <to> <seconds>
//       Moves the slider called <name> from <from> to <to> in steps of 1/30 s over <seconds>,
//       easing in and out, by setting its AXValue, as dragging its knob would.
//
//   film-helper now
//       Prints the time as seconds since 1970 with milliseconds (macOS's bash has no finer clock).
//
//   film-helper wait-file <path> [<seconds>]
//       Waits (default 30 s) for the file to exist and prints when it appeared, as `now` does.
//       film-window creates its movie as it writes the first frame, so this is the film's time
//       zero.

import ApplicationServices
import CoreGraphics
import Foundation

func fail(_ message: String, code: Int32 = 64) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(code)
}

func attribute<T>(_ element: AXUIElement, _ name: String) -> T? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
    return value as? T
}

func children(_ element: AXUIElement) -> [AXUIElement] {
    attribute(element, kAXChildrenAttribute) ?? []
}

func text(_ element: AXUIElement, _ name: String) -> String {
    attribute(element, name) ?? ""
}

func windows(of pid: pid_t, titled title: String?) -> [AXUIElement] {
    let app = AXUIElementCreateApplication(pid)
    let all: [AXUIElement] = attribute(app, kAXWindowsAttribute) ?? []
    guard let title, !title.isEmpty else { return all }
    return all.filter { text($0, kAXTitleAttribute).localizedCaseInsensitiveContains(title) }
}

/// Depth-first, at most `limit` elements, so a huge tree (a web view, a long list) cannot stall.
func walk(_ root: AXUIElement, depth: Int = 0, limit: inout Int, _ visit: (AXUIElement, Int) -> Bool) -> Bool {
    guard limit > 0 else { return false }
    limit -= 1
    if visit(root, depth) { return true }
    for child in children(root) where walk(child, depth: depth + 1, limit: &limit, visit) {
        return true
    }
    return false
}

func describe(_ element: AXUIElement) -> String {
    var parts = [text(element, kAXRoleAttribute)]
    let subrole = text(element, kAXSubroleAttribute)
    if !subrole.isEmpty { parts.append("(\(subrole))") }
    for (label, name) in [("title", kAXTitleAttribute), ("desc", kAXDescriptionAttribute), ("id", kAXIdentifierAttribute)] {
        let value = text(element, name)
        if !value.isEmpty { parts.append("\(label)=\"\(value)\"") }
    }
    if let value: Any = attribute(element, kAXValueAttribute) {
        let shown = "\(value)"
        if !shown.isEmpty, shown.count < 80 { parts.append("value=\"\(shown)\"") }
    }
    return parts.joined(separator: " ")
}

func stamp() -> String { String(format: "%.3f", Date().timeIntervalSince1970) }

let arguments = Array(CommandLine.arguments.dropFirst())
guard let command = arguments.first else { fail("usage: film-helper windows|dump|press|slide|now|wait-file ...") }

if command == "now" {
    print(stamp())
    exit(0)
}
if command == "wait-file" {
    guard arguments.count >= 2 else { fail("usage: film-helper wait-file <path> [<seconds>]") }
    let deadline = Date().addingTimeInterval(arguments.count > 2 ? Double(arguments[2]) ?? 30 : 30)
    while Date() < deadline {
        if FileManager.default.fileExists(atPath: arguments[1]) {
            print(stamp())
            exit(0)
        }
        Thread.sleep(forTimeInterval: 0.01)
    }
    fail("\(arguments[1]) did not appear.", code: 1)
}

guard arguments.count >= 2, let pid = pid_t(arguments[1]) else { fail("film-helper \(command): give a process id") }

switch command {
case "windows":
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    for info in list where (info[kCGWindowOwnerPID as String] as? pid_t) == pid {
        guard let number = info[kCGWindowNumber as String] as? Int,
            let bounds = info[kCGWindowBounds as String] as? [String: CGFloat],
            (info[kCGWindowLayer as String] as? Int) == 0
        else { continue }
        let title = info[kCGWindowName as String] as? String ?? ""
        print("\(number) \(Int(bounds["X"] ?? 0)) \(Int(bounds["Y"] ?? 0)) \(Int(bounds["Width"] ?? 0)) \(Int(bounds["Height"] ?? 0)) \(title)")
    }

case "dump":
    guard AXIsProcessTrusted() else { fail("This process needs Accessibility permission.", code: 1) }
    for window in windows(of: pid, titled: arguments.count > 2 ? arguments[2] : nil) {
        var limit = 4000
        _ = walk(window, limit: &limit) { element, depth in
            print(String(repeating: "  ", count: depth) + describe(element))
            return false
        }
    }

case "press":
    guard arguments.count >= 5 else { fail("usage: film-helper press <pid> <window title> <role> <name> [--within <s>]") }
    guard AXIsProcessTrusted() else { fail("This process needs Accessibility permission.", code: 1) }
    let (title, role, name) = (arguments[2], arguments[3], arguments[4])
    var within = 10.0
    if let index = arguments.firstIndex(of: "--within"), arguments.indices.contains(index + 1), let value = Double(arguments[index + 1]) {
        within = value
    }
    let deadline = Date().addingTimeInterval(within)
    repeat {
        var found: AXUIElement?
        for window in windows(of: pid, titled: title) where found == nil {
            var limit = 4000
            _ = walk(window, limit: &limit) { element, _ in
                guard text(element, kAXRoleAttribute) == role else { return false }
                let names = [kAXTitleAttribute, kAXDescriptionAttribute, kAXIdentifierAttribute].map { text(element, $0) }
                guard names.contains(name) else { return false }
                found = element
                return true
            }
        }
        if let element = found {
            let result: AXError
            if role == kAXRowRole || role == kAXCellRole {
                result = AXUIElementSetAttributeValue(element, kAXSelectedAttribute as CFString, kCFBooleanTrue)
            } else {
                result = AXUIElementPerformAction(element, kAXPressAction as CFString)
            }
            guard result == .success else { fail("Pressing \(role) \"\(name)\" failed (\(result.rawValue)).", code: 1) }
            print("pressed \(role) \"\(name)\"")
            exit(0)
        }
        Thread.sleep(forTimeInterval: 0.25)
    } while Date() < deadline
    fail("No \(role) \"\(name)\" appeared in \(Int(within)) s.", code: 1)

case "slide":
    guard arguments.count == 7, let from = Double(arguments[4]), let to = Double(arguments[5]),
        let seconds = Double(arguments[6])
    else { fail("usage: film-helper slide <pid> <window title> <name> <from> <to> <seconds>") }
    guard AXIsProcessTrusted() else { fail("This process needs Accessibility permission.", code: 1) }
    var slider: AXUIElement?
    for window in windows(of: pid, titled: arguments[2]) where slider == nil {
        var limit = 4000
        _ = walk(window, limit: &limit) { element, _ in
            guard text(element, kAXRoleAttribute) == kAXSliderRole,
                [kAXTitleAttribute, kAXDescriptionAttribute].map({ text(element, $0) }).contains(arguments[3])
            else { return false }
            slider = element
            return true
        }
    }
    guard let slider else { fail("No slider \"\(arguments[3])\".", code: 1) }
    let steps = max(1, Int(seconds * 30))
    for step in 1...steps {
        let progress = Double(step) / Double(steps)
        let eased = progress < 0.5 ? 2 * progress * progress : 1 - pow(-2 * progress + 2, 2) / 2
        AXUIElementSetAttributeValue(slider, kAXValueAttribute as CFString, NSNumber(value: from + (to - from) * eased))
        Thread.sleep(forTimeInterval: 1.0 / 30)
    }
    print("slid \"\(arguments[3])\" to \(to)")

default:
    fail("film-helper: unknown command \(command)")
}
