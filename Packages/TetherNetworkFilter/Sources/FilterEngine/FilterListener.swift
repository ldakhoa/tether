import Foundation
import SimulatorOwner
import TetherNetworkFilter

final class FilterListener: NSObject, NSXPCListenerDelegate {
    let policy = FilterPolicy()
    private let service: NSXPCListener

    init(team: String) {
        service = NSXPCListener(machServiceName: FilterIdentity.serviceName(team: team))
        super.init()
        service.setConnectionCodeSigningRequirement(FilterIdentity.requirement(team: team, forProvider: false))
        service.delegate = self
    }

    func start() {
        policy.start()
        service.resume()
    }

    func stop() {
        policy.stop()
        service.invalidate()
    }

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
        let client = FilterClient(user: connection.effectiveUserIdentifier)
        guard policy.connect(client) else { return false }
        connection.exportedInterface = NSXPCInterface(with: TetherFilterProtocol.self)
        connection.exportedObject = FilterRequests(client: client, policy: policy)
        connection.invalidationHandler = { [policy] in policy.disconnect(client) }
        connection.interruptionHandler = { [policy] in policy.disconnect(client) }
        connection.resume()
        return true
    }
}

final class FilterRequests: NSObject, TetherFilterProtocol {
    private let client: FilterClient
    private let policy: FilterPolicy

    init(client: FilterClient, policy: FilterPolicy) {
        self.client = client
        self.policy = policy
    }

    func request(_ version: Int, operation: Int, device: String, reply: @escaping (Int) -> Void) {
        guard version == FilterIdentity.version, let operation = FilterOperation(rawValue: operation),
              let device = UUID(uuidString: device) else { return reply(FilterReport.incompatible.rawValue) }
        let root = operation == .check || operation == .bringOnline ? nil
            : SimulatorProcesses.resolve(device: device, user: client.user)
        reply(policy.request(operation, device: device, client: client, root: root).rawValue)
    }
}
