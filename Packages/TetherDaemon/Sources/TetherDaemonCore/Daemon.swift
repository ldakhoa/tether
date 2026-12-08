import Foundation
import TetherAgent
import TetherAndroid
import TetherCore
import TetherCoreTesting
import TetherLookin
import TetherPrompts
import TetherRecording
import TetherSimulator
import TetherWebInspector

public enum Daemon {
    public static func run(_ options: DaemonOptions) async throws {
        let output = DaemonOutput(json: options.json)
        let interactive = !options.detached && isatty(STDIN_FILENO) == 1
        let approvals = DaemonApprovals(
            policy: .init(allowAll: options.allowAll, allowed: options.allowed),
            interactive: interactive, output: output
        )
        let (stops, stop) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let signals = [SIGINT, SIGTERM].map { number in
            signal(number, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: number)
            source.setEventHandler { stop.finish() }
            source.resume()
            return source
        }
        defer {
            signals.forEach { $0.cancel() }
            stop.finish()
        }

        let scratch = options.demo && options.stateDirectory == nil
        let state = options.stateDirectory ?? (scratch
            ? FileManager.default.temporaryDirectory.appending(path: "tether-daemon-\(UUID().uuidString)")
            : URL.applicationSupportDirectory.appending(path: "Tether/standalone"))
        try FileManager.default.createDirectory(at: state, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { if scratch { try? FileManager.default.removeItem(at: state) } }

        let backends: [any DeviceBackend] = options.demo
            ? [FakeBackend()]
            : [SimulatorBackend(deviceSetPath: options.deviceSet), AndroidBackend(), AndroidPhysicalBackend()]
        let registry = DeviceRegistry(backends: backends)
        let temporary = TemporarySimulatorRecord(fileURL: state.appending(path: "TemporarySimulators.json"))
        let lookin = LookinClient()
        let recordings = SurfaceRecorder(options: { RecordingOptions(directory: state.appending(path: "Recordings")) })
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, recording: recordings,
            socketURL: options.socket, serverVersion: "standalone",
            options: .init(
                screenshotsFolder: state.appending(path: "Screenshots"),
                downloadsFolder: state.appending(path: "Downloads"),
                derivedDataFolder: state.appending(path: "Builds"),
                cachesFolder: state.appending(path: "Caches"),
                lookin: lookin, prompts: PromptRecognizer(), webInspector: WebInspectorClient(),
                headless: true, temporarySimulators: temporary,
                buildHistoryStore: state.appending(path: "BuildHistory.json")
            )
        )

        await registry.start()
        _ = await registry.refresh()
        await temporary.deleteLeftovers(using: registry)
        try await server.start()
        output.emit("started", "Tether daemon listening on \(options.socket.path)", fields: ["socket": options.socket.path])

        let input: Task<Void, Never>? = interactive ? Task {
            let (lines, writer) = AsyncStream<String>.makeStream()
            Thread.detachNewThread {
                while let line = readLine() {
                    let command = line.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                    if case .terminated = writer.yield(command) { break }
                    if command == "quit" { break }
                }
                writer.finish()
            }
            for await command in lines {
                if command == "quit" {
                    stop.finish()
                    break
                }
                await approvals.answer(command)
            }
            await approvals.close()
        } : nil

        for await _ in stops {}
        input?.cancel()
        await approvals.close()
        await server.stop()
        await recordings.stopAll()
        await lookin.disconnectAll()
        await temporary.deleteOwn(using: registry)
        output.emit("stopped", "Tether daemon stopped.")
    }
}
