import Foundation
import ObjectiveC

func load(_ p: String) {
    if dlopen(p, RTLD_NOW) == nil { print("FAILED \(p): \(String(cString: dlerror()))") } else { print("loaded \(p)") }
}
let images = [
    "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator",
    "/Applications/Xcode.app/Contents/SharedFrameworks/SimulatorKit.framework/SimulatorKit",
    "/System/Library/PrivateFrameworks/AccessibilityPlatformTranslation.framework/AccessibilityPlatformTranslation",
]
images.forEach(load)

func dumpClass(_ name: String) {
    guard let cls: AnyClass = NSClassFromString(name) else { print("!! no class \(name)"); return }
    let sup = class_getSuperclass(cls).map { NSStringFromClass($0) } ?? "-"
    print("== \(name) : \(sup)")
    var n: UInt32 = 0
    if let ms = class_copyMethodList(object_getClass(cls), &n) {
        for i in 0..<Int(n) { print("  + \(NSStringFromSelector(method_getName(ms[i])))") }
        free(ms)
    }
    if let ms = class_copyMethodList(cls, &n) {
        for i in 0..<Int(n) {
            let enc = method_getTypeEncoding(ms[i]).map { String(cString: $0) } ?? ""
            print("  - \(NSStringFromSelector(method_getName(ms[i])))  \(enc)")
        }
        free(ms)
    }
}
func dumpProtocol(_ name: String) {
    guard let p = objc_getProtocol(name) else { print("!! no protocol \(name)"); return }
    print("== @protocol \(name)")
    for (req, inst) in [(true, true), (false, true), (true, false)] {
        var n: UInt32 = 0
        if let ds = protocol_copyMethodDescriptionList(p, req, inst, &n) {
            for i in 0..<Int(n) {
                let sel = ds[i].name.map { NSStringFromSelector($0) } ?? "?"
                let enc = ds[i].types.map { String(cString: $0) } ?? ""
                print("  \(inst ? "-" : "+") \(sel)  \(enc) \(req ? "" : "(optional)")")
            }
            free(ds)
        }
    }
}

let mode = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "list"
if mode == "list" {
    for img in images {
        var n: UInt32 = 0
        print("#### classes in \(img)")
        if let names = objc_copyClassNamesForImage(img, &n) {
            var out: [String] = []
            for i in 0..<Int(n) { out.append(String(cString: names[i])) }
            free(names)
            print(out.sorted().joined(separator: "\n"))
        }
    }
    var pc: UInt32 = 0
    if let protos = objc_copyProtocolList(&pc) {
        var names: [String] = []
        for i in 0..<Int(pc) { names.append(String(cString: protocol_getName(protos[i]))) }
        print("#### protocols (Sim*/AXP*)")
        print(names.filter { $0.hasPrefix("Sim") || $0.hasPrefix("AXP") || $0.contains("Indigo") }.sorted().joined(separator: "\n"))
    }
} else if mode == "class" {
    CommandLine.arguments.dropFirst(2).forEach(dumpClass)
} else if mode == "proto" {
    CommandLine.arguments.dropFirst(2).forEach(dumpProtocol)
}
