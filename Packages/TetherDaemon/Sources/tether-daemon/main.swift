import Foundation
import TetherDaemonCore

let arguments = Array(CommandLine.arguments.dropFirst())
let options: DaemonOptions
do {
    options = try DaemonOptions.parse(arguments)
} catch {
    DaemonOutput(json: arguments.contains("--json")).emit("error", error.localizedDescription)
    exit(64)
}

if options.help {
    print(DaemonOptions.usage)
    exit(0)
}

do {
    try await Daemon.run(options)
} catch {
    DaemonOutput(json: options.json).emit("error", error.localizedDescription)
    exit(1)
}
