import Foundation
import TetherDiagnostics

let usage = """
    usage: tether-diagnostics [--output <file or folder>] [--hours <n>] [--no-logs] [--preview] [--json]

    Collects what helps find a problem with Tether into one .zip on this Mac: the Mac and Xcode,
    simulators, Android tools, real devices, Tether's settings, agent setup, logs and crash reports,
    with who you are removed (home folder, names, computer name, emails, device identifiers, IP and
    MAC addresses). Nothing is sent anywhere. Attach the file to a bug report if you want to.

    Options:
      --output <path>      A .zip file to write, or a folder to put "Tether Diagnostics <date>.zip" in
                           (default: the current folder).
      --hours <n>          How many hours of log to keep (default 24).
      --no-logs            Leave the logs out.
      --preview            Say what would be saved (sections, files, sizes) and save nothing.
      --json               Print the result as JSON.
      --timeout <seconds>  How long one source may take, the logs included (default 10, and 60 for
                           the logs, which a day of `log show` needs).
      --redact <text>      Also remove this text wherever it appears; repeat for several (device names).
      --app-version <v>    Tether's version, shown in the report (default: unknown).
      --app-build <b>      Tether's build, shown in the report (default: unknown).
      --help               Show this text.
    """

struct UsageError: Error, CustomStringConvertible {
    var description: String
}

struct Options {
    var output: String?
    var hours = 24
    var includeLogs = true
    var previewOnly = false
    var json = false
    var timeout: Double?
    var redact: [String] = []
    var appVersion = "unknown"
    var appBuild = "unknown"
    var help = false

    init(_ arguments: [String]) throws {
        var iterator = arguments.makeIterator()
        func value(for flag: String) throws -> String {
            guard let value = iterator.next() else { throw UsageError(description: "\(flag) needs a value") }
            return value
        }
        while let argument = iterator.next() {
            switch argument {
            case "--output": output = try value(for: argument)
            case "--hours":
                guard let hours = Int(try value(for: argument)), hours > 0 else { throw UsageError(description: "--hours takes a whole number above 0") }
                self.hours = hours
            case "--no-logs": includeLogs = false
            case "--preview": previewOnly = true
            case "--json": json = true
            case "--timeout":
                guard let seconds = Double(try value(for: argument)), seconds > 0 else { throw UsageError(description: "--timeout takes seconds above 0") }
                timeout = seconds
            case "--redact": redact.append(try value(for: argument))
            case "--app-version": appVersion = try value(for: argument)
            case "--app-build": appBuild = try value(for: argument)
            case "--help", "-h": help = true
            default: throw UsageError(description: "unknown option \(argument)")
            }
        }
    }
}

func fail(_ message: String, status: Int32) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(status)
}

let options: Options
do {
    options = try Options(Array(CommandLine.arguments.dropFirst()))
} catch {
    fail("tether-diagnostics: \(error)\n\n\(usage)", status: 64)
}
if options.help {
    print(usage)
    exit(0)
}

var configuration = DiagnosticsConfiguration()
configuration.appVersion = options.appVersion
configuration.appBuild = options.appBuild
configuration.includeLogs = options.includeLogs
configuration.logHours = options.hours
if let timeout = options.timeout {
    configuration.sourceTimeout = .seconds(timeout)
    configuration.timeoutOverrides = [:]
}
configuration.extraRedactions = options.redact
// What the app would pass: Tether's own defaults.
configuration.settings = SettingsValue.strings(
    from: UserDefaults.standard.persistentDomain(forName: configuration.bundleIdentifier) ?? [:])

let exporter = DiagnosticsExporter(configuration: configuration)

func printJSON(_ value: some Encodable) {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
    if let data = try? encoder.encode(value) { print(String(decoding: data, as: UTF8.self)) }
}

func describe(_ preview: DiagnosticsPreview) {
    print("Tether Diagnostics: what would be saved (\(preview.fileNames.count) files, \(formatKilobytes(preview.totalBytes)))")
    for section in preview.sections {
        print("\n\(section.title): \(section.status.rawValue)")
        for file in section.files { print("  \(file.name)  \(formatKilobytes(file.bytes))") }
        for problem in section.problems { print("  problem: \(problem)") }
    }
    print("\nAlso: " + preview.overview.map(\.name).joined(separator: ", "))
    print("\nRemoved before saving:")
    for kind in ScrubKind.allCases { print("  \(kind.label): \(preview.removed[kind.rawValue] ?? 0)") }
}

func formatKilobytes(_ bytes: Int) -> String {
    bytes < 1024 ? "\(bytes) bytes" : String(format: "%.1f KB", Double(bytes) / 1024)
}

struct Saved: Encodable {
    var path: String
    var preview: DiagnosticsPreview
}

let report = await exporter.collect()
if options.previewOnly {
    if options.json { printJSON(report.preview) } else { describe(report.preview) }
    exit(0)
}

let destination = options.output.map { URL(filePath: ($0 as NSString).expandingTildeInPath) }
    ?? URL(filePath: FileManager.default.currentDirectoryPath, directoryHint: .isDirectory)
do {
    let saved = try report.write(to: destination)
    if options.json {
        printJSON(Saved(path: saved.path(percentEncoded: false), preview: report.preview))
    } else {
        print("Saved \(saved.path(percentEncoded: false))")
        let problems = report.sections.filter { $0.status == .failed || $0.status == .problems }
        if !problems.isEmpty {
            print("Some sections could not be collected completely: " + problems.map(\.title).joined(separator: ", ") + ". README.txt says what failed.")
        }
    }
} catch {
    fail("tether-diagnostics: could not save the file: \(error.localizedDescription)", status: 1)
}
