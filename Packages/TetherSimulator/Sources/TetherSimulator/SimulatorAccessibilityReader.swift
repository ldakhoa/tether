import Foundation
import Synchronization
import TetherCore
import TetherSimulatorBridge

/// Keeps one `SimulatorAccessibilityHelper` running in a simulator and hands its connection to the
/// accessibility reads of every session with that simulator.
///
/// Reading never waits for it. The program is built (once per Mac and version) and started in the
/// background the first time a read asks for it; until it is ready, and whenever it ends or stops
/// answering, reads go through CoreSimulator as they would without it.
final class SimulatorAccessibilityReader: Sendable {
    private enum State {
        case stopped
        case starting
        case running(Process, TSBAXReader)
        /// Not tried again before this time.
        case failed(until: ContinuousClock.Instant)
    }

    private let simctl: Simctl
    private let udid: String
    private let directory: URL
    private let state = Mutex(State.stopped)

    private static let readers = Mutex<[String: SimulatorAccessibilityReader]>([:])
    /// Longest wait for the program to say it is ready. The app in front loads its accessibility
    /// support when it is first asked, which takes a second or more after a boot.
    private static let startTimeout: TimeInterval = 20

    /// The reader of one simulator, shared by the process. Nil when `TETHER_SIM_AX_READER=0`.
    static func shared(simctl: Simctl, udid: String) -> SimulatorAccessibilityReader? {
        guard ProcessInfo.processInfo.environment["TETHER_SIM_AX_READER"] != "0" else { return nil }
        return readers.withLock { readers in
            if let reader = readers[udid] { return reader }
            let reader = SimulatorAccessibilityReader(simctl: simctl, udid: udid)
            readers[udid] = reader
            return reader
        }
    }

    init(simctl: Simctl, udid: String, directory: URL = SimulatorAccessibilityHelper.cacheDirectory) {
        self.simctl = simctl
        self.udid = udid
        self.directory = directory
    }

    /// The connection when the program is ready. Otherwise starts it and returns nil.
    func connection() -> TSBAXReader? {
        let (reader, start) = state.withLock { state -> (TSBAXReader?, Bool) in
            switch state {
            case .running(let process, let reader) where process.isRunning: return (reader, false)
            case .starting: return (nil, false)
            case .failed(let until) where ContinuousClock.now < until: return (nil, false)
            case .running, .failed, .stopped:
                state = .starting
                return (nil, true)
            }
        }
        if start { Task.detached(priority: .userInitiated) { await self.start() } }
        return reader
    }

    /// Ends the program. The next read starts it again.
    func stop() {
        let process = state.withLock { state -> Process? in
            defer { state = .stopped }
            if case .running(let process, _) = state { return process }
            return nil
        }
        if let process, process.isRunning { process.terminate() }
    }

    private func start() async {
        do {
            let program = try await SimulatorAccessibilityHelper.ensureBuilt(in: directory, developerDirectory: simctl.developerDirectory)
            let (process, reader) = try launch(program)
            let ready = (try? await runBlocking { reader.waitUntilReady(Self.startTimeout) }) ?? false
            guard ready else {
                guard process.isRunning else { throw DeviceError.operationFailed("The accessibility reader ended before it was ready.") }
                process.terminate()
                throw DeviceError.timedOut("the accessibility reader")
            }
            state.withLock { $0 = .running(process, reader) }
        } catch {
            if ProcessInfo.processInfo.environment["TETHER_SIM_DEBUG"] != nil {
                FileHandle.standardError.write(Data("[tether-sim] no accessibility reader: \(error.localizedDescription)\n".utf8))
            }
            state.withLock { $0 = .failed(until: .now + .seconds(60)) }
        }
    }

    private func launch(_ program: URL) throws -> (Process, TSBAXReader) {
        let process = Process()
        let input = Pipe()
        let output = Pipe()
        simctl.configure(process, arguments: ["spawn", udid, program.path, udid, String(SimulatorAccessibilityHelper.idleSeconds)])
        process.standardInput = input
        process.standardOutput = output
        process.standardError = ProcessInfo.processInfo.environment["TETHER_SIM_DEBUG"] == nil ? FileHandle.nullDevice : FileHandle.standardError
        // The connection owns copies of both ends, so it outlives the pipes' own handles.
        let reader = TSBAXReader(input: dup(input.fileHandleForWriting.fileDescriptor), output: dup(output.fileHandleForReading.fileDescriptor))
        try process.run()
        // Close our other ends: the program must see the end of its input when this process
        // ends, and the connection the end of the output when the program does.
        try? input.fileHandleForReading.close()
        try? input.fileHandleForWriting.close()
        try? output.fileHandleForReading.close()
        try? output.fileHandleForWriting.close()
        return (process, reader)
    }
}
