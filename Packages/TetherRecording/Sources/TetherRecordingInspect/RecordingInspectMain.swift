import Darwin
import Foundation

@main
enum RecordingInspectMain {
    static func main() async {
        let result = await RecordingInspectCommand.run(Array(CommandLine.arguments.dropFirst()))
        FileHandle.standardOutput.write(Data(result.stdout.utf8))
        FileHandle.standardError.write(Data(result.stderr.utf8))
        exit(result.status)
    }
}
