import Foundation

/// The Mac and Tether: names, versions, hardware class, memory, disk and uptime. No serial number
/// and no hardware UUID: it never asks for them.
public struct SystemSource: DiagnosticSource {
    public let id = "system"
    public let title = "This Mac and Tether"
    public let summary = "Tether's version, macOS, the Mac's model, chip, memory, memory pressure, free disk space and uptime."
    public let primaryFile = "system.txt"

    public init() {}

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        let configuration = context.configuration
        var lines = Lines()

        lines.heading("Tether")
        lines.field("App", configuration.appName)
        lines.field("Version", configuration.appVersion)
        lines.field("Build", configuration.appBuild)
        lines.field("Bundle identifier", configuration.bundleIdentifier)
        lines.field("Report made", formatDate(context.now))

        lines.heading("This Mac")
        let version = await sysctlOrTool(Tools.swVers, ["-productVersion"], context, &lines)
        let build = await sysctlOrTool(Tools.swVers, ["-buildVersion"], context, &lines)
        if version != nil || build != nil {
            lines.field("macOS", [version, build.map { "(\($0))" }].compactMap { $0 }.joined(separator: " "))
        }
        if let model = await sysctl("hw.model", context, &lines) { lines.field("Mac model", model) }
        if let chip = await sysctl("machdep.cpu.brand_string", context, &lines) { lines.field("Chip", chip) }
        if let architecture = await sysctl("hw.machine", context, &lines) { lines.field("Architecture", architecture) }
        if let memory = await sysctl("hw.memsize", context, &lines) {
            if let bytes = Int64(memory) { lines.field("Memory", formatBytes(bytes)) } else { lines.failure("hw.memsize", "unexpected value") }
        }
        if let level = await sysctl("kern.memorystatus_vm_pressure_level", context, &lines) {
            lines.field("Memory pressure", Self.pressure(level))
        }
        if let free = await freeSpace(context, &lines) { lines.field("Free space on the home volume", free) }
        if let boot = await sysctl("kern.boottime", context, &lines) {
            if let seconds = Self.bootSeconds(boot) {
                lines.field("Uptime", formatDuration(context.now.timeIntervalSince1970 - seconds))
            } else {
                lines.failure("kern.boottime", "unexpected value")
            }
        }
        return SourceOutput(
            files: [lines.file(primaryFile, about: "Tether and this Mac, one fact per line.")], problems: lines.problems)
    }

    private func sysctl(_ name: String, _ context: SourceContext, _ lines: inout Lines) async -> String? {
        await sysctlOrTool(Tools.sysctl, ["-n", name], context, &lines)
    }

    private func sysctlOrTool(_ tool: String, _ arguments: [String], _ context: SourceContext, _ lines: inout Lines) async -> String? {
        guard let output = await context.text(tool, arguments, into: &lines) else { return nil }
        let value = output.trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? nil : value
    }

    /// "123.4 GB of 494.4 GB" from `df -k <home>`.
    private func freeSpace(_ context: SourceContext, _ lines: inout Lines) async -> String? {
        guard let output = await context.text(Tools.df, ["-k", context.home], into: &lines) else { return nil }
        let rows = output.split(whereSeparator: \.isNewline)
        guard rows.count >= 2 else {
            lines.failure("df -k", "unexpected output")
            return nil
        }
        let columns = rows[1].split(whereSeparator: \.isWhitespace)
        guard columns.count >= 4, let total = Int64(columns[1]), let available = Int64(columns[3]) else {
            lines.failure("df -k", "unexpected output")
            return nil
        }
        return "\(formatBytes(available * 1024)) of \(formatBytes(total * 1024))"
    }

    static func pressure(_ level: String) -> String {
        switch level {
        case "1": "normal"
        case "2": "warning"
        case "4": "critical"
        default: "unknown (\(level))"
        }
    }

    /// The `sec` of `{ sec = 1764000000, usec = 123456 } Thu Dec  4 …`.
    static func bootSeconds(_ value: String) -> TimeInterval? {
        guard let match = value.firstMatch(of: /sec\s*=\s*(\d+)/) else { return nil }
        return TimeInterval(match.1)
    }
}

/// The tools the sources run, as absolute paths.
enum Tools {
    static let sysctl = "/usr/sbin/sysctl"
    static let swVers = "/usr/bin/sw_vers"
    static let df = "/bin/df"
    static let xcrun = "/usr/bin/xcrun"
    static let xcodeSelect = "/usr/bin/xcode-select"
    static let xcodebuild = "/usr/bin/xcodebuild"
    static let log = "/usr/bin/log"
    static let pgrep = "/usr/bin/pgrep"
}
