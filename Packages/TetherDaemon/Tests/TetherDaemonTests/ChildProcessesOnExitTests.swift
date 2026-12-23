import Darwin
import Foundation
import Testing

/// What the daemon starts for a real iPhone or iPad does not end with it by itself: macOS leaves a
/// child running when its parent exits.
@Suite("Child processes when the daemon stops")
struct ChildProcessesOnExitTests {
    private static let udid = "00000000-0000-0000-0000-00000000A001"

    /// A developer folder whose `xcrun` stands in for `devicectl`: it lists one iPhone that is
    /// connected, and never answers when asked for that phone's lock state.
    private func developerFolder(in root: URL) throws -> URL {
        let folder = root.appending(path: "Developer")
        let tools = folder.appending(path: "usr/bin")
        try FileManager.default.createDirectory(at: tools, withIntermediateDirectories: true)
        let list = """
            {"info":{"outcome":"success","jsonVersion":5},"result":{"devices":[{"identifier":"\(Self.udid)",
            "properties":{"connection":{"pairingState":"paired","state":"connected","transportType":"wired"},
            "hardware":{"deviceType":"iPhone","platform":"iOS","reality":"physical","udid":"\(Self.udid)"},
            "state":{"name":"Test iPhone"}}}]}}
            """
        try Data(list.utf8).write(to: folder.appending(path: "devices.json"))
        let tool = tools.appending(path: "xcrun")
        try Data("""
            #!/bin/sh
            folder="${0%/usr/bin/xcrun}"
            case "$*" in
            *"list devices"*)
                while [ "$1" != --json-output ]; do shift; done
                /bin/cp "$folder/devices.json" "$2" ;;
            *lockState*)
                echo $$ > "$folder/pid.new" && /bin/mv "$folder/pid.new" "$folder/pid"
                exec /bin/sleep 600 ;;
            esac
            """.utf8).write(to: tool)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: tool.path)
        return folder
    }

    @Test func aCommandForARealDeviceEndsWithTheDaemon() async throws {
        let root = URL(filePath: "/tmp/td-children-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let developer = try developerFolder(in: root)
        let home = root.appending(path: "Home")
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
        let daemon = try TestDaemon(
            // Serves the one device named here and no other backend's.
            arguments: ["--physical-simulator", Self.udid, "--state-dir", root.appending(path: "State").path],
            demo: false,
            environment: ["DEVELOPER_DIR": developer.path, "HOME": home.path, "CFFIXED_USER_HOME": home.path]
        )
        _ = try await daemon.event("started")
        let client = try TestMCP(socket: daemon.socket)
        _ = try client.initialize()
        _ = try client.call("list_devices")

        let record = developer.appending(path: "pid")
        let deadline = ContinuousClock.now + .seconds(15)
        while !FileManager.default.fileExists(atPath: record.path), .now < deadline {
            try await Task.sleep(for: .milliseconds(25))
        }
        let text = try String(contentsOf: record, encoding: .utf8)
        let child = try #require(pid_t(text.trimmingCharacters(in: .whitespacesAndNewlines)))
        #expect(kill(child, 0) == 0)

        try await daemon.stop()
        let outlivedTheDaemon = kill(child, 0) == 0
        if outlivedTheDaemon { kill(child, SIGKILL) }
        #expect(!outlivedTheDaemon)
    }
}
