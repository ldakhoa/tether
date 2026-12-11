// Prints what the view probe in a running simulator app serves. Used by Fixture/live-check.sh,
// and handy when changing the probe.
//
//   tether-viewprobe env --udid <udid> --bundle <id> --library <dylib> [--simctl]
//   tether-viewprobe apps --udid <udid>
//   tether-viewprobe hierarchy --udid <udid> --bundle <id>
//   tether-viewprobe details --udid <udid> --bundle <id> (--id <n> | --accessibility-id <s>)
//   tether-viewprobe layer-image --udid <udid> --bundle <id> (--id <n> | --accessibility-id <s>) --out <png> [--sublayers]
//   tether-viewprobe screenshot --udid <udid> --bundle <id> --out <png>
//   tether-viewprobe raw --udid <udid> --bundle <id> --method <name> [--id <n>]
//
// Every command takes --root <folder> for a socket folder other than the default.
import Foundation
import TetherViewProbe

struct Arguments {
    var command: String
    var options: [String: String] = [:]
    var flags: Set<String> = []

    init(_ arguments: [String]) throws {
        guard let command = arguments.first else { throw Failure.usage }
        self.command = command
        var index = 1
        while index < arguments.count {
            let argument = arguments[index]
            guard argument.hasPrefix("--") else { throw Failure.message("Unexpected argument \(argument).") }
            let name = String(argument.dropFirst(2))
            if ["simctl", "json", "sublayers"].contains(name) {
                flags.insert(name)
                index += 1
            } else {
                guard index + 1 < arguments.count else { throw Failure.message("--\(name) needs a value.") }
                options[name] = arguments[index + 1]
                index += 2
            }
        }
    }

    func required(_ name: String) throws -> String {
        guard let value = options[name] else { throw Failure.message("--\(name) is required.") }
        return value
    }
}

enum Failure: Error {
    case usage
    case message(String)
}

func number(_ value: Double) -> String {
    value.rounded() == value && abs(value) < 1e9 ? String(Int64(value)) : String(format: "%.2f", value)
}

func describe(_ rect: CGRect) -> String {
    "(\(number(rect.minX)), \(number(rect.minY)), \(number(rect.width)), \(number(rect.height)))"
}

func line(for node: ViewProbeNode) -> String {
    var parts = [(node.kind == .layer ? "layer " : "") + node.name + " #\(node.id)"]
    if node.window != nil { parts[0] = "window " + parts[0] }
    parts.append(describe(node.frame))
    if node.bounds.origin != .zero { parts.append("bounds origin (\(number(node.bounds.minX)), \(number(node.bounds.minY)))") }
    if node.isHidden { parts.append("hidden") }
    if node.alpha < 1 { parts.append("alpha \(number(node.alpha))") }
    if node.clipsToBounds { parts.append("clips") }
    if node.transform != nil { parts.append("transformed") }
    if let color = node.backgroundColor, color.alpha > 0 { parts.append("bg \(color.hex)") }
    if let role = node.swiftUIRole { parts.append("SwiftUI \(role.rawValue)") }
    if let controller = node.viewController { parts.append("vc \(controller.name)") }
    if node.isSecureTextEntry { parts.append("secure") }
    if let text = node.text { parts.append("\"\(text)\"") }
    if let placeholder = node.placeholder { parts.append("placeholder \"\(placeholder)\"") }
    if let identifier = node.accessibilityIdentifier { parts.append("[\(identifier)]") }
    if let label = node.accessibilityLabel, label != node.text { parts.append("label \"\(label)\"") }
    if let window = node.window { parts.append(window.isKey ? "key, level \(number(window.level))" : "level \(number(window.level))") }
    return parts.joined(separator: "  ")
}

func printTree(_ nodes: [ViewProbeNode], indent: String = "") {
    for node in nodes {
        print(indent + line(for: node))
        for element in node.accessibilityElements {
            var parts = ["\(indent)    · accessibility element"]
            if let label = element.label { parts.append("\"\(label)\"") }
            if let identifier = element.identifier { parts.append("[\(identifier)]") }
            parts.append(describe(element.screenFrame))
            print(parts.joined(separator: "  "))
        }
        printTree(node.children, indent: indent + "  ")
    }
}

func run() async throws {
    let arguments = try Arguments(Array(CommandLine.arguments.dropFirst()))
    var configuration = ViewProbeClient.Configuration()
    if let root = arguments.options["root"] {
        configuration.socketFolder = ViewProbeSocketFolder(root: URL(filePath: root, directoryHint: .isDirectory))
    }
    let client = ViewProbeClient(configuration: configuration)
    let device = ViewProbeDevice.simulator(try arguments.required("udid"))

    func app() async throws -> ViewProbeApp {
        try await client.app(try arguments.required("bundle"), on: device)
    }

    func targetID(in app: ViewProbeApp) async throws -> UInt64 {
        if let id = arguments.options["id"] {
            guard let value = UInt64(id) else { throw Failure.message("--id must be a number.") }
            return value
        }
        let identifier = try arguments.required("accessibility-id")
        guard let node = try await client.hierarchy(of: app).node(accessibilityIdentifier: identifier) else {
            throw Failure.message("No view has the accessibility identifier \(identifier).")
        }
        return node.id
    }

    switch arguments.command {
    case "env":
        let library = URL(filePath: try arguments.required("library"))
        let environment = try client.launchEnvironment(for: device, bundleIdentifier: try arguments.required("bundle"), library: library)
        let prefix = arguments.flags.contains("simctl") ? "SIMCTL_CHILD_" : ""
        for (key, value) in environment.sorted(by: { $0.key < $1.key }) { print("\(prefix)\(key)=\(value)") }

    case "apps":
        for app in try await client.apps(on: device) {
            print("\(app.bundleIdentifier)  pid \(app.processID)  \(app.state.rawValue)  \(app.socketPath)")
        }

    case "hierarchy":
        let hierarchy = try await client.hierarchy(of: try await app())
        print("\(hierarchy.app.displayName): \(hierarchy.nodeCount) nodes\(hierarchy.isTruncated ? " (truncated)" : ""), state \(hierarchy.app.state.rawValue)")
        printTree(hierarchy.windows)

    case "details":
        let app = try await app()
        let details = try await client.details(of: app, id: try await targetID(in: app))
        print("\(details.displayName ?? details.className) #\(details.id)  \(details.classChain.joined(separator: " : "))")
        for group in details.groups {
            print("\(group.title)")
            for property in group.properties { print("  \(property.title): \(property.value.summary)") }
        }
        if let layout = details.layout {
            print("Auto Layout")
            print("  translatesAutoresizingMaskIntoConstraints: \(layout.translatesAutoresizingMaskIntoConstraints)")
            print("  ambiguous: \(layout.hasAmbiguousLayout)")
            let width = layout.intrinsicWidth.map(number) ?? "none"
            let height = layout.intrinsicHeight.map(number) ?? "none"
            print("  intrinsic content size: \(width) × \(height)")
            print("  hugging: H \(number(Double(layout.contentHugging.horizontal))), V \(number(Double(layout.contentHugging.vertical)))")
            print("  compression resistance: H \(number(Double(layout.compressionResistance.horizontal))), V \(number(Double(layout.compressionResistance.vertical)))")
            print("Constraints (\(layout.constraints.count))")
            for (constraint, text) in zip(layout.constraints, details.constraintDescriptions) {
                var notes = [constraint.axes.map(\.rawValue).joined(separator: "+")]
                if constraint.isFromAutoresizingMask { notes.append("autoresizing mask") }
                if constraint.isFromContentSize { notes.append("content size") }
                if let identifier = constraint.identifier { notes.append("id \(identifier)") }
                if !constraint.affectsLayout { notes.append("does not decide the frame") }
                print("  \(text)    (\(notes.joined(separator: ", ")))")
            }
        }

    case "layer-image", "screenshot":
        let app = try await app()
        let sublayers = arguments.flags.contains("sublayers")
        let image =
            arguments.command == "screenshot"
            ? try await client.screenshot(of: app)
            : try await client.layerImage(of: app, layerID: try await targetID(in: app), sublayers: sublayers)
        let output = URL(filePath: try arguments.required("out"))
        try image.png.write(to: output)
        var description = "\(output.path): \(image.pixelWidth)×\(image.pixelHeight) px at \(number(image.scale))x"
        if sublayers { description += image.includesSublayers ? ", with sublayers" : ", the layer alone (an older probe)" }
        print(description)

    case "raw":
        var parameters: [String: Int64] = [:]
        if let id = arguments.options["id"], let value = Int64(id) { parameters["id"] = value }
        let (json, attachment) = try await client.rawRequest(try arguments.required("method"), parameters: parameters, in: try await app())
        FileHandle.standardOutput.write(json)
        print("")
        if !attachment.isEmpty { print("(attachment: \(attachment.count) bytes)") }

    default:
        throw Failure.usage
    }
    await client.disconnectAll()
}

do {
    try await run()
} catch Failure.usage {
    FileHandle.standardError.write(Data("usage: tether-viewprobe env|apps|hierarchy|details|layer-image|screenshot|raw --udid <udid> [options]\n".utf8))
    exit(64)
} catch Failure.message(let message) {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(64)
} catch {
    FileHandle.standardError.write(Data((error.localizedDescription + "\n").utf8))
    exit(1)
}
