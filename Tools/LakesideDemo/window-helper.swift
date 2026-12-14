// Small Mac-side helpers for record.sh, compiled once per run:
//
//   window-helper window-id <pid>
//       Prints "<window id> <x> <y> <width> <height>" (points, top-left origin) for the largest
//       ordinary window of that process, for `screencapture -l`. Reading window numbers, owners
//       and frames needs no Screen Recording permission (only titles do, and they are not read).
//       Exits 1 while the process has no such window.
//
//   window-helper prefs-save <domain> <file.plist>
//   window-helper prefs-restore <domain> <file.plist>
//       Saves an app's preferences, then puts every key back as it was: keys the run added are
//       removed, keys it changed get their old value. The Debug build of Tether keeps its own
//       preferences (selection, window frames, connected agents); the demo run should leave a
//       contributor's as it found them. Prints the names of the keys it put back.

import CoreGraphics
import Foundation

func fail(_ message: String, code: Int32 = 64) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(code)
}

func windowID(pid: Int32) {
    let windows = CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] ?? []
    var best: (id: Int, frame: CGRect)?
    for window in windows {
        guard (window[kCGWindowOwnerPID as String] as? Int32) == pid,
            (window[kCGWindowLayer as String] as? Int) == 0,
            let number = window[kCGWindowNumber as String] as? Int,
            let bounds = window[kCGWindowBounds as String] as? NSDictionary,
            let frame = CGRect(dictionaryRepresentation: bounds),
            frame.width >= 300, frame.height >= 300
        else { continue }
        if best.map({ frame.width * frame.height > $0.frame.width * $0.frame.height }) ?? true {
            best = (number, frame)
        }
    }
    guard let best else { exit(1) }
    print(best.id, Int(best.frame.minX), Int(best.frame.minY), Int(best.frame.width), Int(best.frame.height))
}

func preferences(of domain: String) -> [String: Any] {
    let app = domain as CFString
    guard let keys = CFPreferencesCopyKeyList(app, kCFPreferencesCurrentUser, kCFPreferencesAnyHost) as? [String],
        !keys.isEmpty
    else { return [:] }
    let values = CFPreferencesCopyMultiple(keys as CFArray, app, kCFPreferencesCurrentUser, kCFPreferencesAnyHost)
    return values as? [String: Any] ?? [:]
}

func savePreferences(domain: String, to path: String) {
    let data: Data
    do {
        data = try PropertyListSerialization.data(fromPropertyList: preferences(of: domain), format: .binary, options: 0)
        try data.write(to: URL(filePath: path))
    } catch {
        fail("could not save the preferences of \(domain): \(error)", code: 1)
    }
}

func restorePreferences(domain: String, from path: String) {
    guard let data = FileManager.default.contents(atPath: path),
        let saved = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any]
    else { fail("no saved preferences at \(path)", code: 1) }
    let app = domain as CFString
    let current = preferences(of: domain)
    var restored: [String] = []
    for key in Set(current.keys).union(saved.keys).sorted() {
        let before = saved[key].map { $0 as AnyObject }
        let now = current[key].map { $0 as AnyObject }
        if let before, let now, before.isEqual(now) { continue }
        if before == nil && now == nil { continue }
        CFPreferencesSetValue(key as CFString, before as CFPropertyList?, app, kCFPreferencesCurrentUser, kCFPreferencesAnyHost)
        restored.append(key)
    }
    CFPreferencesSynchronize(app, kCFPreferencesCurrentUser, kCFPreferencesAnyHost)
    print(restored.isEmpty ? "nothing changed" : restored.joined(separator: ", "))
}

let arguments = Array(CommandLine.arguments.dropFirst())
switch (arguments.first, arguments.count) {
case ("window-id", 2):
    guard let pid = Int32(arguments[1]) else { fail("window-id needs a process id") }
    windowID(pid: pid)
case ("prefs-save", 3):
    savePreferences(domain: arguments[1], to: arguments[2])
case ("prefs-restore", 3):
    restorePreferences(domain: arguments[1], from: arguments[2])
default:
    fail("usage: helper window-id <pid> | prefs-save <domain> <file> | prefs-restore <domain> <file>")
}
