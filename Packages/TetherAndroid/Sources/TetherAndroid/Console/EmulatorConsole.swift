import Foundation
import Synchronization
import TetherCore

/// The emulator's text console (`telnet localhost <console port>`): one command per line, each
/// answered with "OK" or "KO: <reason>".
///
/// Used for what only the console does well: stopping the emulator, the simulated location,
/// and multi-touch and key events when the emulator was started without gRPC.
final class EmulatorConsole: Sendable {
    private let socket: LoopbackSocket
    private let lock = Mutex(())
    private let buffer = Mutex(Data())

    /// Connects and signs in with the token in `~/.emulator_console_auth_token` when the
    /// emulator asks for one.
    init(port: Int, tokenURL: URL = EmulatorConsole.defaultTokenURL, timeout: Duration = .seconds(10)) throws {
        socket = try LoopbackSocket(port: port, timeout: min(timeout, .seconds(5)))
        socket.setReadTimeout(timeout)
        let greeting = try readReply()
        guard greeting.hasPrefix("Android Console:") else {
            throw DeviceError.operationFailed("Port \(port) is not an Android emulator console.")
        }
        if greeting.contains("Authentication required"), let token = Self.token(at: tokenURL) {
            _ = try command("auth \(token)")
        }
    }

    static func avdName(port: Int) -> String? {
        guard let console = try? EmulatorConsole(port: port, timeout: .milliseconds(350)) else { return nil }
        defer { console.close() }
        return try? console.command("avd name")
    }

    deinit {
        socket.close()
    }

    /// The console's auth token, which also guards gRPC when the emulator runs with
    /// `-grpc-use-token`. Nil when there is none.
    static func token(at url: URL = defaultTokenURL) -> String? {
        guard let token = try? String(contentsOf: url, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines),
            !token.isEmpty
        else { return nil }
        return token
    }

    static var defaultTokenURL: URL {
        URL.homeDirectory.appending(path: ".emulator_console_auth_token")
    }

    func close() {
        try? socket.write(Data("quit\r\n".utf8))
        socket.close()
    }

    /// Sends one command and returns the text before its "OK". Throws with the reason on "KO".
    @discardableResult
    func command(_ line: String) throws -> String {
        try lock.withLock { _ in
            try socket.write(Data((line + "\r\n").utf8))
            return try readReply()
        }
    }

    func commandAsync(_ line: String) async throws -> String {
        try await runBlocking { try self.command(line) }
    }

    /// Reads lines until "OK" or "KO: …".
    private func readReply() throws -> String {
        var lines: [String] = []
        while true {
            let line = try readLine()
            if line == "OK" { return lines.joined(separator: "\n") }
            if line.hasPrefix("KO") {
                throw DeviceError.operationFailed("The emulator console refused: \(line.dropFirst(2).trimmingCharacters(in: .whitespaces.union(.punctuationCharacters)))")
            }
            lines.append(line)
        }
    }

    private func readLine() throws -> String {
        while true {
            if let line = buffer.withLock({ buffer -> String? in
                guard let newline = buffer.firstIndex(of: 0x0A) else { return nil }
                let line = buffer[buffer.startIndex..<newline]
                buffer.removeSubrange(buffer.startIndex...newline)
                return String(decoding: line, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            }) {
                return line
            }
            var chunk = [UInt8](repeating: 0, count: 4096)
            let count = try chunk.withUnsafeMutableBytes { try socket.read(into: $0.baseAddress!, count: 4096) }
            if count <= 0 { throw DeviceError.operationFailed("The emulator console closed the connection.") }
            buffer.withLock { $0.append(contentsOf: chunk[0..<count]) }
        }
    }
}
