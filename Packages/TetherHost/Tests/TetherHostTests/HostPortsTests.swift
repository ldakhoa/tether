import Foundation
import Synchronization
import Testing
@testable import TetherHost

@Suite struct HostPortsTests {
    @Test func onlyARunningVirtualDeviceHasPorts() async {
        let ports = HostPorts()
        #expect(await !ports.simulator("not a simulator", owns: 8081, to: nil, ipv6: false))
        #expect(await !ports.simulator(UUID().uuidString, owns: 8081, to: nil, ipv6: false))
        #expect(await ports.adbPort(of: "No_Such_Emulator_\(UUID().uuidString)") == nil)
        #expect(await ports.adbSign(Data(repeating: 1, count: 19), for: "No_Such_Emulator") == nil)
    }

    @Test func thePortsOfAdbEmulatorsAndTetherAreReserved() {
        let ports = HostPorts()
        for port: UInt16 in [5037, 5555, 5601, 48631, 48633, 48637, 48632, 48634, 48638, 48651, 48652, 48653] {
            #expect(ports.reserves(port), "\(port)")
        }
        for port: UInt16 in [3000, 8081, 9000] { #expect(!ports.reserves(port), "\(port)") }
    }

    @Test func aReadNobodyWaitsForIsSkipped() async {
        let reads = BlockingReads(name: "test", atOnce: 1)
        let (started, start) = AsyncStream.makeStream(of: Void.self)
        let turn = DispatchSemaphore(value: 0)
        let first = Task { await reads.read { start.yield(); turn.wait(); return 1 } }
        for await _ in started { break }
        let ran = Flag()
        let second = Task { await reads.read { ran.set(); return 2 } }
        second.cancel()
        // The first read still has the only turn.
        let third = Task { await reads.read { 3 } }
        turn.signal()
        #expect(await first.value == 1)
        #expect(await second.value == nil)
        #expect(await third.value == 3)
        #expect(!ran.isSet)
    }
}

private final class Flag: Sendable {
    private let value = Mutex(false)

    var isSet: Bool { value.withLock { $0 } }

    func set() { value.withLock { $0 = true } }
}
