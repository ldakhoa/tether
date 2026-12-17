import Foundation
import Synchronization

public protocol FilterChannel: Sendable {
    func request(_ operation: FilterOperation, device: UUID) async -> FilterReport
    func close()
}

public final class SystemFilterChannel: FilterChannel, @unchecked Sendable {
    private let connection: NSXPCConnection
    private let closed = Mutex(false)

    public init?() {
        guard let team = FilterIdentity.team else { return nil }
        connection = NSXPCConnection(machServiceName: FilterIdentity.serviceName(team: team), options: .privileged)
        connection.setCodeSigningRequirement(FilterIdentity.requirement(team: team, forProvider: true))
        connection.remoteObjectInterface = NSXPCInterface(with: TetherFilterProtocol.self)
        connection.interruptionHandler = { [weak self] in self?.close() }
        connection.invalidationHandler = { [weak self] in self?.closed.withLock { $0 = true } }
        connection.resume()
    }

    deinit { connection.invalidate() }

    public func close() {
        let alreadyClosed = closed.withLock { closed in
            defer { closed = true }
            return closed
        }
        if !alreadyClosed { connection.invalidate() }
    }

    public func request(_ operation: FilterOperation, device: UUID) async -> FilterReport {
        guard !Task.isCancelled, !closed.withLock({ $0 }) else { return .unavailable }
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                let answer = FilterAnswer(continuation)
                DispatchQueue.global().asyncAfter(deadline: .now() + 2) { [weak self] in
                    if answer.finish(.unavailable) { self?.close() }
                }
                let proxy = connection.remoteObjectProxyWithErrorHandler { [weak self] _ in
                    if answer.finish(.unavailable) { self?.close() }
                }
                guard let provider = proxy as? TetherFilterProtocol else {
                    close()
                    answer.finish(.unavailable)
                    return
                }
                provider.request(FilterIdentity.version, operation: operation.rawValue, device: device.uuidString) { [weak self] value in
                    guard let self, !self.closed.withLock({ $0 }) else {
                        answer.finish(.unavailable)
                        return
                    }
                    answer.finish(FilterReport(rawValue: value) ?? .incompatible)
                }
            }
        } onCancel: { close() }
    }
}

private final class FilterAnswer: Sendable {
    private let pending: Mutex<CheckedContinuation<FilterReport, Never>?>

    init(_ continuation: CheckedContinuation<FilterReport, Never>) {
        pending = Mutex(continuation)
    }

    @discardableResult
    func finish(_ result: FilterReport) -> Bool {
        let answer = pending.withLock { pending in
            defer { pending = nil }
            return pending
        }
        answer?.resume(returning: result)
        return answer != nil
    }
}
