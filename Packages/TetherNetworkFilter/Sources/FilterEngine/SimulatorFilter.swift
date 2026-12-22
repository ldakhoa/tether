import Darwin
import Foundation
import Network
import NetworkExtension
import SimulatorOwner
import Synchronization
import TetherNetworkFilter

@objc(TetherSimulatorFilter)
public final class SimulatorFilter: NEFilterDataProvider, @unchecked Sendable {
    private struct ProviderState {
        var startup: UUID?
        var listener: FilterListener?
    }
    private let state = Mutex(ProviderState())

    public override func startFilter(completionHandler: @escaping @Sendable (Error?) -> Void) {
        guard let team = FilterIdentity.team else { return completionHandler(CocoaError(.executableNotLoadable)) }
        let startup = UUID()
        state.withLock { state in
            state.listener?.stop()
            state = ProviderState(startup: startup)
        }
        let settings = NEFilterSettings(rules: [], defaultAction: .filterData)
        apply(settings) { [self] error in
            if let error { return completionHandler(error) }
            let started = state.withLock { state in
                guard state.startup == startup else { return false }
                let service = FilterListener(team: team)
                service.start()
                state = ProviderState(listener: service)
                return true
            }
            completionHandler(started ? nil : CocoaError(.userCancelled))
        }
    }

    public override func stopFilter(with reason: NEProviderStopReason, completionHandler: @escaping () -> Void) {
        state.withLock { state in
            state.listener?.stop()
            state = ProviderState()
        }
        completionHandler()
    }

    public override func handleNewFlow(_ flow: NEFilterFlow) -> NEFilterNewFlowVerdict {
        guard let policy = state.withLock({ $0.listener?.policy }), flow.direction == .outbound,
              let socket = flow as? NEFilterSocketFlow,
              case .hostPort(let host, let port) = socket.remoteFlowEndpoint,
              !FilterPolicy.exempt(host: host, port: port.rawValue, udp: socket.socketProtocol == IPPROTO_UDP)
        else { return .allow() }
        let app = flow.sourceAppAuditToken
        if blocks(app, policy: policy) { return .drop() }
        let process = flow.sourceProcessAuditToken
        return process != app && blocks(process, policy: policy) ? .drop() : .allow()
    }

    private func blocks(_ token: Data?, policy: FilterPolicy) -> Bool {
        guard let token, token.count == MemoryLayout<audit_token_t>.size else { return false }
        var audit = token.withUnsafeBytes { $0.loadUnaligned(as: audit_token_t.self) }
        let user = audit_token_to_euid(audit)
        let pid = audit_token_to_pid(audit)
        guard policy.blocks(pid: pid, user: user, process: SimulatorProcesses.process) else { return false }
        var path = [UInt8](repeating: 0, count: 4096)
        return proc_pidpath_audittoken(&audit, &path, UInt32(path.count)) > 0
    }
}
