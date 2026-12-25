import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

// Which windows of the simulator's log a recent-lines read asks for, with a made-up log.

struct SimulatorLogWindowTests {
    private static func lines(_ count: Int, _ message: String) -> [LogEntry] {
        (0..<count).map { LogEntry(date: Date(timeIntervalSince1970: Double($0)), process: "Test", message: message) }
    }

    @Test(arguments: [LogLevel.debug, .info, .notice])
    func enoughRecentLinesEndAnUnfilteredRead(level: LogLevel) async throws {
        var windows: [Int] = []
        let result = try await SimulatorLog.newest(matching: LogFilter(minimumLevel: level), seconds: 300, limit: 3) {
            windows.append($0)
            return Self.lines(3, "window \($0)")
        }
        #expect(windows == [30])
        #expect(result == Self.lines(3, "window 30"))
    }

    @Test func tooFewRecentLinesReadTheWholeWindow() async throws {
        var windows: [Int] = []
        let result = try await SimulatorLog.newest(matching: LogFilter(), seconds: 300, limit: 3) {
            windows.append($0)
            return Self.lines(2, "window \($0)")
        }
        #expect(windows == [30, 300])
        #expect(result == Self.lines(2, "window 300"))
    }

    @Test func theWholeWindowStillStartsWhereItWasAskedFor() async throws {
        var windows: [Int] = []
        _ = try await SimulatorLog.newest(matching: LogFilter(), seconds: 300, limit: 3) {
            windows.append($0)
            if windows.count == 1 { try await Task.sleep(for: .milliseconds(1100)) }
            return []
        }
        #expect(windows.first == 30)
        #expect(windows.last! > 300)
    }

    @Test(arguments: [
        LogFilter(process: "Test"),
        LogFilter(subsystem: "com.example.test"),
        LogFilter(messageContains: "failed"),
        LogFilter(minimumLevel: .error),
        LogFilter(minimumLevel: .fault),
    ])
    func aFilteredReadAsksForTheWholeWindowOnly(filter: LogFilter) async throws {
        var windows: [Int] = []
        _ = try await SimulatorLog.newest(matching: filter, seconds: 300, limit: 3) {
            windows.append($0)
            return []
        }
        #expect(windows == [300])
    }

    @Test(arguments: [30, 5])
    func aShortWindowIsReadOnce(seconds: Int) async throws {
        var windows: [Int] = []
        _ = try await SimulatorLog.newest(matching: LogFilter(), seconds: seconds, limit: 3) {
            windows.append($0)
            return []
        }
        #expect(windows == [seconds])
    }

    @Test func anErrorFromTheFirstReadIsPassedOn() async {
        var windows: [Int] = []
        var passedOn: DeviceError?
        do {
            _ = try await SimulatorLog.newest(matching: LogFilter(), seconds: 300, limit: 3) {
                windows.append($0)
                if windows.count == 1 { throw DeviceError.operationFailed("no log") }
                return []
            }
        } catch {
            passedOn = error as? DeviceError
        }
        #expect(passedOn == .operationFailed("no log"))
        #expect(windows == [30])
    }

    @Test func cancellingBetweenTheReadsStopsTheSecond() async {
        let read = Task { () -> (windows: [Int], cancelled: Bool) in
            var windows: [Int] = []
            do {
                _ = try await SimulatorLog.newest(matching: LogFilter(), seconds: 300, limit: 3) {
                    windows.append($0)
                    withUnsafeCurrentTask { $0?.cancel() }
                    return []
                }
                return (windows, false)
            } catch {
                return (windows, error is CancellationError)
            }
        }
        let outcome = await read.value
        #expect(outcome.windows == [30])
        #expect(outcome.cancelled)
    }
}
