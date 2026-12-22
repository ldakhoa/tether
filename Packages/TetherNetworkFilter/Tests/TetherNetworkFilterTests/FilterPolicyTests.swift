import Foundation
import Network
import Synchronization
import Testing
import TetherNetworkFilter
@testable import FilterEngine
@testable import SimulatorOwner

struct FilterPolicyTests {
    private let owner = FilterClient(user: 501)
    private let device = UUID()
    private let root = ProcessIdentity(pid: 200, parent: 1, user: 501, birth: 35, name: "launchd_sim")
    private var target: SimulatorRoot { SimulatorRoot(device: device, process: root) }

    @Test func onlyChildrenOfTheRightBootAreBlocked() {
        let policy = FilterPolicy()
        policy.start()
        #expect(policy.connect(owner))
        #expect(policy.request(.takeOffline, device: device, client: owner, root: target) == .offline)
        let nodes: [pid_t: ProcessIdentity] = [
            root.pid: root,
            201: ProcessIdentity(pid: 201, parent: 200, user: 501, birth: 38, name: "helper"),
            202: ProcessIdentity(pid: 202, parent: 201, user: 501, birth: 39, name: "app"),
            203: ProcessIdentity(pid: 203, parent: 200, user: 502, birth: 39, name: "other"),
            204: ProcessIdentity(pid: 204, parent: 200, user: 501, birth: 32, name: "old"),
            205: ProcessIdentity(pid: 205, parent: 1, user: 501, birth: 43, name: "launchd_sim"),
            206: ProcessIdentity(pid: 206, parent: 205, user: 501, birth: 44, name: "app"),
            207: ProcessIdentity(pid: 207, parent: 208, user: 501, birth: 48, name: "cycle"),
            208: ProcessIdentity(pid: 208, parent: 207, user: 501, birth: 48, name: "cycle"),
        ]
        for pid: pid_t in 199...209 {
            let blocked = policy.blocks(pid: pid, user: 501) { nodes[$0] }
            #expect(blocked == [200, 201, 202].contains(pid))
        }
        #expect(!policy.blocks(pid: 202, user: 502) { _ in Issue.record("Looked at another user"); return nil })
        let reused = ProcessIdentity(pid: 200, parent: 1, user: 501, birth: 36, name: "launchd_sim")
        #expect(!policy.blocks(pid: 202, user: 501) { $0 == 200 ? reused : nodes[$0] })
        #expect(policy.request(.renew, device: device, client: owner,
                               root: SimulatorRoot(device: device, process: reused)) == .online)
        #expect(!policy.hasLease(for: 501))
    }

    @Test func exemptionsAreLimitedToLoopbackAndUDPResolverTraffic() {
        for host in ["127.0.0.1", "127.99.0.1", "::1", "::ffff:127.0.0.1", "localhost", "LOCALHOST."] {
            #expect(FilterPolicy.exempt(host: NWEndpoint.Host(host), port: 8081, udp: false))
        }
        for host in ["192.0.2.5", "2001:db8::1", "::ffff:192.0.2.5", "localhost.example.com"] {
            #expect(FilterPolicy.exempt(host: NWEndpoint.Host(host), port: 53, udp: true))
            #expect(!FilterPolicy.exempt(host: NWEndpoint.Host(host), port: 53, udp: false))
            #expect(!FilterPolicy.exempt(host: NWEndpoint.Host(host), port: 5353, udp: true))
            #expect(!FilterPolicy.exempt(host: NWEndpoint.Host(host), port: 443, udp: false))
        }
    }

    @Test func onlyAConnectedOwnerCanBlockOrReleaseTheDevice() {
        let policy = FilterPolicy()
        #expect(!policy.connect(owner))
        policy.start()
        let other = FilterClient(user: owner.user)
        #expect(!policy.connect(FilterClient(user: 0)))
        #expect(policy.connect(owner))
        #expect(policy.connect(other))
        #expect(policy.request(.read, device: device, client: owner, root: target) == .online)
        #expect(policy.request(.takeOffline, device: device, client: owner, root: nil) == .unidentified)
        #expect(policy.request(.takeOffline, device: UUID(), client: owner, root: target) == .unidentified)
        #expect(!policy.hasLease(for: owner.user))
        #expect(policy.request(.takeOffline, device: device, client: owner, root: target) == .offline)
        for operation in [FilterOperation.read, .bringOnline, .renew, .takeOffline] {
            #expect(policy.request(operation, device: device, client: other, root: target) == .occupied)
        }
        #expect(policy.request(.bringOnline, device: device, client: owner, root: nil) == .online)
        #expect(!policy.hasLease(for: owner.user))
        #expect(policy.request(.takeOffline, device: device, client: owner, root: target) == .offline)
        policy.disconnect(owner)
        #expect(!policy.hasLease(for: owner.user))
        #expect(policy.request(.takeOffline, device: device, client: owner, root: target) == .unavailable)
        #expect(policy.request(.takeOffline, device: device, client: other, root: target) == .offline)
        policy.stop()
        #expect(!policy.hasLease(for: owner.user))
        policy.start()
        #expect(policy.request(.renew, device: device, client: other, root: target) == .unavailable)
    }

    @Test func lateRenewalsAndReadsCannotKeepAStaleDeviceOffline() {
        let time = Mutex(ContinuousClock.now)
        let policy = FilterPolicy { time.withLock { $0 } }
        policy.start()
        #expect(policy.connect(owner))
        #expect(policy.request(.takeOffline, device: device, client: owner, root: target) == .offline)
        time.withLock { $0 += .seconds(5) }
        #expect(policy.request(.renew, device: device, client: owner, root: target) == .offline)
        time.withLock { $0 += .seconds(5) }
        #expect(policy.request(.read, device: device, client: owner, root: target) == .offline)
        time.withLock { $0 += .seconds(5) }
        #expect(!policy.hasLease(for: owner.user))
        #expect(policy.request(.renew, device: device, client: owner, root: target) == .online)
    }

    @Test func matchesOnlyTheBootstrapArgumentNotEnvironmentOrAnotherDevice() {
        let path = "/tmp/Devices/\(device.uuidString)/data/var/run/launchd_bootstrap.plist"
        let executable = "/usr/libexec/launchd_sim"
        let arguments = [executable, "launchd_sim", path]
        #expect(SimulatorProcesses.identifies(device, in: arguments))
        #expect(!SimulatorProcesses.identifies(UUID(), in: arguments))
        #expect(!SimulatorProcesses.identifies(device, in: arguments + [path]))
        #expect(!SimulatorProcesses.identifies(device, in: ["/tmp/other", path]))
        #expect(!SimulatorProcesses.identifies(device, in: [executable, path + ".bak"]))
        #expect(!SimulatorProcesses.identifies(device, in: [executable, path.replacingOccurrences(of: "/var/run/", with: "/other/")]))
        #expect(!SimulatorProcesses.identifies(device, in: [executable, path.replacingOccurrences(of: "/Devices/", with: "/other/")]))
        var bytes = withUnsafeBytes(of: Int32(2)) { Array($0) }
        bytes += Array("\(executable)\0\0launchd_sim\0\0\(path)\0".utf8)
        let parsed = SimulatorProcesses.parseArguments(bytes[...])
        #expect(parsed == [executable, "launchd_sim", ""])
        #expect(!SimulatorProcesses.identifies(device, in: parsed))
        #expect(SimulatorProcesses.parseArguments(bytes.prefix(10)).isEmpty)
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["TETHER_TEST_FILTER_ROOT"] == "1"))
    func identifyDisposableSimulatorWithoutInstallingAFilter() throws {
        let environment = ProcessInfo.processInfo.environment
        try #require(environment["TETHER_SIM_HELD"] == "1")
        let identifier = try #require(UUID(uuidString: environment["TETHER_SIM_UDIDS"] ?? ""))
        let resolved = try #require(SimulatorProcesses.resolve(device: identifier, user: getuid()))
        let policy = FilterPolicy()
        let local = FilterClient(user: getuid())
        policy.start()
        #expect(policy.connect(local))
        #expect(policy.request(.takeOffline, device: identifier, client: local, root: resolved) == .offline)
        #expect(policy.blocks(pid: resolved.process.pid, user: getuid(), process: SimulatorProcesses.process))
        #expect(!policy.blocks(pid: getpid(), user: getuid(), process: SimulatorProcesses.process))
    }
}
