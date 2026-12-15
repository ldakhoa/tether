import Foundation
import Network
import TetherCore

/// An ordered byte stream. Closing it must unblock outstanding reads and writes.
protocol AccessibilityChannel: Sendable {
    func receive(_ count: Int) async throws -> Data
    func send(_ bytes: Data) async throws
    func close()
}

private final class AccessibilityConnection: AccessibilityChannel {
    private let connection: NWConnection

    init(_ endpoint: RemoteHIDEndpoint) throws {
        guard let port = NWEndpoint.Port(rawValue: endpoint.port), let address = IPv6Address(endpoint.address) else {
            throw DeviceError.operationFailed("The device has no valid accessibility service address.")
        }
        connection = NWConnection(host: .ipv6(address), port: port, using: .tcp)
        connection.stateUpdateHandler = { [weak connection] state in
            if case .waiting = state { connection?.cancel() }
        }
        connection.start(queue: DispatchQueue(label: "dev.tether.physical.accessibility"))
    }

    func receive(_ count: Int) async throws -> Data {
        var bytes = Data(capacity: count)
        while bytes.count < count {
            try Task.checkCancellation()
            let chunk = try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Data, any Error>) in
                connection.receive(minimumIncompleteLength: 1, maximumLength: count - bytes.count) { data, _, _, _ in
                    if let data, !data.isEmpty {
                        continuation.resume(returning: data)
                    } else {
                        continuation.resume(throwing: RemoteAXReader.disconnected)
                    }
                }
            }
            bytes.append(chunk)
        }
        return bytes
    }

    func send(_ bytes: Data) async throws {
        try Task.checkCancellation()
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            connection.send(content: bytes, completion: .contentProcessed { error in
                if error != nil { continuation.resume(throwing: RemoteAXReader.disconnected) }
                else { continuation.resume() }
            })
        }
    }

    func close() { connection.cancel() }
}

/// Each read needs a new subscription. Repeating the subscription on an open connection can
/// replay an old screen. Simultaneous callers share only the read in flight.
actor RemoteAXReader {
    typealias Open = @Sendable () async throws -> any AccessibilityChannel
    fileprivate static let disconnected = DeviceError.operationFailed("The device closed its accessibility connection.")
    private let open: Open
    private let timeout: Duration
    private var active: Task<UIElement, any Error>?
    private var invalidated = false

    init(timeout: Duration = .seconds(20), open: @escaping Open) {
        self.timeout = timeout
        self.open = open
    }

    static func connect(to endpoint: RemoteHIDEndpoint) throws -> any AccessibilityChannel {
        try AccessibilityConnection(endpoint)
    }

    func invalidate() {
        invalidated = true
        active?.cancel()
    }

    func read() async throws -> UIElement {
        try Task.checkCancellation()
        guard !invalidated else { throw CancellationError() }
        if let active {
            let tree = try await active.value
            try Task.checkCancellation()
            return tree
        }
        let task = Task { [open, timeout] in
            try await withThrowingTaskGroup(of: UIElement.self) { group in
                defer { group.cancelAll() }
                group.addTask {
                    try await Task.sleep(for: timeout)
                    throw DeviceError.timedOut("the device's accessibility tree")
                }
                group.addTask {
                    do {
                        return try await Self.subscribe(try await open(), retryIfSilent: true)
                    } catch AccessibilityTree.Failure.changed {
                        // A transition between pushes. Let the screen settle and ask once more.
                        try await Task.sleep(for: .milliseconds(150))
                    } catch let error as DeviceError where error == Self.disconnected {
                        try Task.checkCancellation()
                    }
                    return try await Self.subscribe(try await open(), retryIfSilent: false)
                }
                guard let tree = try await group.next() else { throw CancellationError() }
                return tree
            }
        }
        active = task
        defer { active = nil }
        return try await withTaskCancellationHandler {
            try await task.value
        } onCancel: {
            task.cancel()
        }
    }

    private static func subscribe(_ channel: any AccessibilityChannel, retryIfSilent: Bool) async throws -> UIElement {
        // A subscription opened just after another can stay silent. Retry once, within the same
        // overall deadline, unless a tree has begun arriving. Large trees take several seconds.
        let idle = retryIfSilent ? Task {
            try await Task.sleep(for: .seconds(6))
            channel.close()
        } : nil
        defer {
            idle?.cancel()
            channel.close()
        }
        return try await withTaskCancellationHandler {
            typealias DTX = AccessibilityDTX
            let capabilities = ["com.apple.private.DTXConnection": 1, "com.apple.private.DTXBlockCompression": 0]
            try await channel.send(DTX.call(DTX.capabilities, capabilities as NSDictionary, id: 1))
            let peer = try await DTX.read(from: channel)
            guard peer.selector == DTX.capabilities else { throw DTX.invalid }
            if let reply = peer.reply { try await channel.send(reply) }
            try await channel.send(DTX.call(DTX.subscribe, NSNumber(value: true), id: 2))
            var pair = AccessibilityTree()
            let unsubscribe = try DTX.call(DTX.subscribe, NSNumber(value: false), id: 3)
            do {
                while true {
                    try Task.checkCancellation()
                    let message = try await DTX.read(from: channel)
                    if let reply = message.reply { try await channel.send(reply) }
                    guard message.selector == DTX.push else { continue }
                    idle?.cancel()
                    if let tree = try pair.accept(message.argument) {
                        try? await channel.send(unsubscribe)
                        return tree
                    }
                }
            } catch {
                if !Task.isCancelled { try? await channel.send(unsubscribe) }
                throw error
            }
        } onCancel: {
            channel.close()
        }
    }
}
