// Mac-side helpers for record.sh's loop scene (SCENE=loop), compiled once per run:
//
//   loop-helper now
//       Prints the time as seconds since 1970 with milliseconds (macOS's bash has no clock finer
//       than a second).
//
//   loop-helper created <file>
//       Prints when the file was created, as `now` does: when record-window's film began, which
//       is where the timeline's times count from.
//
//   loop-helper derived-folder <project.xcodeproj>
//       Prints the name of the folder Tether's Build & Run builds that project in, under the
//       Debug app's Caches/Builds folder (`derived_data_folder` in tether-core's build.rs: the
//       file's stem, a dash and the FNV-1a hash of the path as given). The scene builds there
//       before filming, so the filmed builds are incremental, and deletes it afterwards.
//
//   loop-helper approve <pid> <hold seconds> once|always [--within <s>]
//                       [<record-window> <seconds> <out.mov>]
//       Waits (up to two minutes, or <s> seconds after which it prints `not-asked` and exits 0)
//       for Tether's approval panel, the window of process <pid> with an
//       "Allow Once" button, leaves it on screen for <hold seconds>, then answers it with the
//       panel's own controls through Accessibility actions (AXPress), not with mouse or keyboard
//       events: `once` presses Allow Once; `always` opens the Allow menu and presses
//       "Always for <agent>". With a record-window path it also films the panel for <seconds>,
//       from the moment it is found, to <out.mov> (the main window's film does not include the
//       panel, which is a window of its own), and answers only once that film is saved. Prints
//       `shown <time>`, `title`, `detail`, `requester`, `window <id>` and `answered <time>` lines
//       (times as `now` prints them), and `answered-elsewhere` when someone at the Mac answered
//       the panel first. The process that runs it needs Accessibility permission (System
//       Settings ▸ Privacy & Security ▸ Accessibility).
//
//   loop-helper note <timeline.jsonl> <origin> <id> <start> <end> <command>
//       Appends one step to the timeline: {"id", "t", "end", "command", "output"}, with the times
//       as seconds since <origin> and the output read from standard input.
//
//   loop-helper timeline <timeline.jsonl> <timeline.json>
//       Writes the steps as one JSON array, the file compose.sh reads.

import ApplicationServices
import CoreGraphics
import Foundation

func fail(_ message: String, code: Int32 = 64) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(code)
}

func now() -> Double { Date().timeIntervalSince1970 }

func stamp(_ time: Double) -> String { String(format: "%.3f", time) }

func say(_ line: String) {
    print(line)
    fflush(stdout)
}

// MARK: - Derived data folder

func derivedFolder(for project: String) -> String {
    var hash: UInt64 = 0xcbf2_9ce4_8422_2325
    for byte in project.utf8 {
        hash ^= UInt64(byte)
        hash = hash &* 0x0100_0000_01b3
    }
    let name = (project as NSString).lastPathComponent
    let stem = (name as NSString).deletingPathExtension
    let safe = String(stem.map { $0.isLetter || $0.isNumber || $0 == "-" ? $0 : "_" })
    return "\(safe.isEmpty ? "Project" : safe)-\(String(format: "%016llx", hash))"
}

// MARK: - Accessibility

func attribute<T>(_ element: AXUIElement, _ name: String) -> T? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
    return value as? T
}

func children(_ element: AXUIElement) -> [AXUIElement] {
    attribute(element, kAXChildrenAttribute) ?? []
}

func title(_ element: AXUIElement) -> String {
    for name in [kAXTitleAttribute, kAXDescriptionAttribute] {
        if let text: String = attribute(element, name), !text.isEmpty { return text }
    }
    return ""
}

func role(_ element: AXUIElement) -> String {
    attribute(element, kAXRoleAttribute) ?? ""
}

/// The first element under `root` (breadth first, a few levels deep) that matches.
func find(_ root: AXUIElement, depth: Int = 12, where matches: (AXUIElement) -> Bool) -> AXUIElement? {
    var level = [root]
    for _ in 0..<depth {
        var next: [AXUIElement] = []
        for element in level {
            if matches(element) { return element }
            next.append(contentsOf: children(element))
        }
        if next.isEmpty { return nil }
        level = next
    }
    return nil
}

/// Tether's approval panel and its Allow Once button, if it is up.
func approvalPanel(of app: AXUIElement) -> (window: AXUIElement, allowOnce: AXUIElement)? {
    let windows: [AXUIElement] = attribute(app, kAXWindowsAttribute) ?? []
    for window in windows {
        if let button = find(window, where: { role($0) == kAXButtonRole && title($0) == "Allow Once" }) {
            return (window, button)
        }
    }
    return nil
}

/// The panel's window number, from the window list (owner, layer and size need no Screen
/// Recording permission): the process's window above the normal layer about as wide as the panel.
func panelWindowID(pid: Int32) -> Int? {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] ?? []
    for window in windows {
        guard (window[kCGWindowOwnerPID as String] as? Int32) == pid,
            (window[kCGWindowLayer as String] as? Int ?? 0) > 0,
            let number = window[kCGWindowNumber as String] as? Int,
            let bounds = window[kCGWindowBounds as String] as? NSDictionary,
            let frame = CGRect(dictionaryRepresentation: bounds),
            frame.width >= 300, frame.width <= 700, frame.height >= 100
        else { continue }
        return number
    }
    return nil
}

func press(_ element: AXUIElement, what: String) {
    let result = AXUIElementPerformAction(element, kAXPressAction as CFString)
    guard result == .success else { fail("Could not press \(what) (AXError \(result.rawValue)).", code: 1) }
}

func approve(pid: Int32, hold: Double, choice: String, within: Double, recording: (tool: String, seconds: String, out: String)?) {
    guard AXIsProcessTrusted() else {
        fail("This terminal needs Accessibility permission to answer Tether's prompt "
            + "(System Settings ▸ Privacy & Security ▸ Accessibility).", code: 1)
    }
    let app = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(app, 2)
    let deadline = now() + within
    var panel: (window: AXUIElement, allowOnce: AXUIElement)?
    while panel == nil {
        guard now() < deadline else {
            if within < 120 { say("not-asked"); exit(0) }
            fail("Tether's approval panel did not appear.", code: 1)
        }
        panel = approvalPanel(of: app)
        if panel == nil { usleep(50_000) }
    }
    let shown = now()
    say("shown \(stamp(shown))")
    var filming: Process?
    // What the panel says, for the transcript: the title, the detail and who asks, in order.
    var texts: [String] = []
    func collect(_ element: AXUIElement, depth: Int) {
        guard depth < 12 else { return }
        if role(element) == kAXStaticTextRole, let value: String = attribute(element, kAXValueAttribute),
            !value.isEmpty {
            texts.append(value.replacingOccurrences(of: "\n", with: " "))
        }
        for child in children(element) { collect(child, depth: depth + 1) }
    }
    collect(panel!.window, depth: 0)
    for (label, text) in zip(["title", "detail", "requester"], texts) { say("\(label) \(text)") }
    if let recording {
        var id: Int?
        for _ in 0..<40 where id == nil {
            id = panelWindowID(pid: pid)
            if id == nil { usleep(25_000) }
        }
        if let id {
            say("window \(id)")
            let process = Process()
            filming = process
            process.executableURL = URL(filePath: recording.tool)
            process.arguments = [String(id), recording.seconds, recording.out]
            process.standardOutput = FileHandle.nullDevice
            do { try process.run() } catch { FileHandle.standardError.write(Data("Could not film the panel: \(error)\n".utf8)) }
        } else {
            FileHandle.standardError.write(Data("The approval panel's window was not found; it is not filmed.\n".utf8))
        }
    }
    // Hold the panel on screen (and until its film is saved: a window that goes away while it is
    // filmed can leave the film unfinished). Someone at the Mac may answer it first; then there
    // is nothing to press, and the time it went away is when it was answered.
    while now() < shown + hold || filming?.isRunning == true {
        if approvalPanel(of: app) == nil {
            say("answered-elsewhere")
            say("answered \(stamp(now()))")
            return
        }
        usleep(50_000)
    }

    switch choice {
    case "once":
        press(panel!.allowOnce, what: "Allow Once")
    case "always":
        let menuRoles: Set<String> = [kAXMenuButtonRole, kAXPopUpButtonRole, kAXButtonRole]
        var found: AXUIElement?
        for _ in 0..<20 where found == nil {
            found = find(panel!.window, where: { menuRoles.contains(role($0)) && title($0) == "Allow" })
            if found == nil { usleep(50_000) }
        }
        guard let menu = found else {
            FileHandle.standardError.write(Data("The panel's elements:\n".utf8))
            func dump(_ element: AXUIElement, _ depth: Int) {
                guard depth < 12 else { return }
                let line = String(repeating: "  ", count: depth) + "\(role(element)) \"\(title(element))\"\n"
                FileHandle.standardError.write(Data(line.utf8))
                for child in children(element) { dump(child, depth + 1) }
            }
            dump(panel!.window, 0)
            fail("The panel has no Allow menu.", code: 1)
        }
        press(menu, what: "the Allow menu")
        var item: AXUIElement?
        for _ in 0..<60 where item == nil {
            item = find(menu, where: { role($0) == kAXMenuItemRole && title($0).hasPrefix("Always for ") })
                ?? find(app, depth: 6, where: { role($0) == kAXMenuItemRole && title($0).hasPrefix("Always for ") })
            if item == nil { usleep(50_000) }
        }
        guard let item else {
            // Close the menu again rather than leave it open on someone's screen.
            AXUIElementPerformAction(menu, kAXCancelAction as CFString)
            fail("The Allow menu has no \"Always for …\" item (an agent that has not said who it is).", code: 1)
        }
        press(item, what: title(item))
    default:
        fail("approve takes once or always")
    }
    say("answered \(stamp(now()))")
}

// MARK: - Timeline

func note(file: String, origin: Double, id: String, start: Double, end: Double, command: String) {
    let output = String(decoding: FileHandle.standardInput.readDataToEndOfFile(), as: UTF8.self)
    let entry: [String: Any] = [
        "id": id,
        "t": ((start - origin) * 100).rounded() / 100,
        "end": ((end - origin) * 100).rounded() / 100,
        "command": command,
        "output": output.trimmingCharacters(in: .newlines),
    ]
    guard let data = try? JSONSerialization.data(withJSONObject: entry, options: [.sortedKeys]) else {
        fail("could not write the step \(id)", code: 1)
    }
    let url = URL(filePath: file)
    if !FileManager.default.fileExists(atPath: file) { FileManager.default.createFile(atPath: file, contents: nil) }
    guard let handle = try? FileHandle(forWritingTo: url) else { fail("cannot write \(file)", code: 1) }
    handle.seekToEndOfFile()
    handle.write(data + Data("\n".utf8))
    try? handle.close()
}

func timeline(from lines: String, to file: String) {
    let text = (try? String(contentsOfFile: lines, encoding: .utf8)) ?? ""
    let entries = text.split(separator: "\n").compactMap {
        try? JSONSerialization.jsonObject(with: Data($0.utf8))
    }
    guard let data = try? JSONSerialization.data(withJSONObject: entries, options: [.prettyPrinted, .sortedKeys]) else {
        fail("could not write \(file)", code: 1)
    }
    do { try data.write(to: URL(filePath: file)) } catch { fail("could not write \(file): \(error)", code: 1) }
}

// MARK: - Main

let arguments = Array(CommandLine.arguments.dropFirst())
switch arguments.first {
case "now":
    print(stamp(now()))
case "created" where arguments.count == 2:
    guard let date = (try? FileManager.default.attributesOfItem(atPath: arguments[1]))?[.creationDate] as? Date else {
        fail("no file at \(arguments[1])", code: 1)
    }
    print(stamp(date.timeIntervalSince1970))
case "derived-folder" where arguments.count == 2:
    print(derivedFolder(for: arguments[1]))
case "approve" where arguments.count >= 4:
    guard let pid = Int32(arguments[1]), let hold = Double(arguments[2]) else { fail("approve <pid> <hold> once|always") }
    var rest = Array(arguments.dropFirst(4))
    var within = 120.0
    if rest.count >= 2, rest[0] == "--within", let seconds = Double(rest[1]) {
        within = seconds
        rest.removeFirst(2)
    }
    guard rest.isEmpty || rest.count == 3 else { fail("approve <pid> <hold> once|always [--within <s>] [<record-window> <seconds> <out.mov>]") }
    let recording = rest.count == 3 ? (rest[0], rest[1], rest[2]) : nil
    approve(pid: pid, hold: hold, choice: arguments[3], within: within, recording: recording)
case "note" where arguments.count == 7:
    guard let origin = Double(arguments[2]), let start = Double(arguments[4]), let end = Double(arguments[5]) else {
        fail("note <file> <origin> <id> <start> <end> <command>")
    }
    note(file: arguments[1], origin: origin, id: arguments[3], start: start, end: end, command: arguments[6])
case "timeline" where arguments.count == 3:
    timeline(from: arguments[1], to: arguments[2])
default:
    fail("""
        usage: loop-helper now | created <file> | derived-folder <project> | approve <pid> <hold> once|always \
        [<record-window> <seconds> <out.mov>] | note <file> <origin> <id> <start> <end> <command> \
        | timeline <jsonl> <json>
        """)
}
