import Darwin
import Foundation
@testable import TetherWebInspector

/// A stand-in for webinspectord on a Unix socket in the temporary directory. It answers the
/// introduction, the application list and listings, and plays one `WIRTypeWebPage` page whose
/// commands come wrapped in `Target.sendMessageToTarget`, as the real service does. `Page.navigate`
/// swaps the target (provisional target, then commit), like a cross-process navigation.
final class ScriptedServer: @unchecked Sendable {
    let path: String
    private let lock = NSLock()
    private var listener: Int32 = -1
    private var clients: [Int32] = []
    private var target = "page-1"
    private(set) var received: [RPCMessage] = []
    /// Target ids the inner commands were sent to, in order, with their methods.
    private(set) var innerCommands: [(target: String, method: String)] = []
    /// Every `Runtime.evaluate` expression, in order.
    private(set) var expressions: [String] = []
    var applications: [String: PlistItem] = [
        "PID:10": .dictionary([
            "WIRApplicationIdentifierKey": .string("PID:10"),
            "WIRApplicationBundleIdentifierKey": .string("dev.example.app"),
            "WIRApplicationNameKey": .string("Example"),
            "WIRIsApplicationProxyKey": .bool(false),
            "WIRIsApplicationActiveKey": .integer(1),
        ])
    ]

    init() throws {
        path = NSTemporaryDirectory() + "twi-\(UUID().uuidString.prefix(8)).sock"
        listener = socket(AF_UNIX, SOCK_STREAM, 0)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { buffer in
            let bytes = Array(path.utf8.prefix(buffer.count - 1))
            buffer.copyBytes(from: bytes)
        }
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(listener, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0, listen(listener, 4) == 0 else { throw WireError("cannot listen on \(path)") }
        Thread.detachNewThread { [self] in acceptLoop() }
    }

    /// Lists the page as held by this inspector connection (Safari's Web Inspector, another client).
    var pageInUseBy: String?

    /// The app quits: every client hears `_rpc_applicationDisconnected:`.
    func disconnectApplication() {
        lock.lock()
        let all = clients
        lock.unlock()
        for fd in all {
            send("_rpc_applicationDisconnected:", ["WIRApplicationIdentifierKey": .string("PID:10")], on: fd)
        }
    }

    func stop() {
        lock.lock()
        let all = clients + [listener]
        clients = []
        lock.unlock()
        for fd in all { Darwin.shutdown(fd, SHUT_RDWR); Darwin.close(fd) }
        unlink(path)
    }

    var commands: [(target: String, method: String)] {
        lock.lock()
        defer { lock.unlock() }
        return innerCommands
    }

    var messages: [RPCMessage] {
        lock.lock()
        defer { lock.unlock() }
        return received
    }

    private func acceptLoop() {
        while true {
            let fd = accept(listener, nil, nil)
            guard fd >= 0 else { return }
            // A client that hung up must not end the test process with SIGPIPE.
            var on: Int32 = 1
            setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
            lock.lock()
            clients.append(fd)
            lock.unlock()
            Thread.detachNewThread { [self] in readLoop(fd) }
        }
    }

    private func readLoop(_ fd: Int32) {
        var buffer = Data()
        var chunk = [UInt8](repeating: 0, count: 65536)
        while true {
            let count = read(fd, &chunk, chunk.count)
            guard count > 0 else { return }
            buffer.append(contentsOf: chunk[0..<count])
            guard let messages = try? RPCMessage.parse(&buffer) else { return }
            for message in messages { handle(message, on: fd) }
        }
    }

    private func send(_ selector: String, _ argument: [String: PlistItem], on fd: Int32) {
        guard let frame = try? RPCMessage(selector: selector, argument: argument).framed() else { return }
        frame.withUnsafeBytes { _ = write(fd, $0.baseAddress, $0.count) }
    }

    /// Messages longer than this go out in chunks, as the real service splits large ones.
    var chunkSize = 200

    private func sendJSON(_ json: JSONValue, to sender: String, on fd: Int32) {
        let data = json.encoded()
        var parts: [(Data, String)] = []
        if data.count <= chunkSize {
            parts = [(data, "WIRMessageDataTypeFull")]
        } else {
            var offset = 0
            while offset < data.count {
                let end = min(offset + chunkSize, data.count)
                parts.append((data.subdata(in: offset..<end), end == data.count ? "WIRMessageDataTypeFinalChunk" : "WIRMessageDataTypeChunk"))
                offset = end
            }
        }
        for (part, type) in parts {
            send(
                "_rpc_applicationSentData:",
                [
                    "WIRApplicationIdentifierKey": .string("PID:10"), "WIRDestinationKey": .string(sender),
                    "WIRMessageDataKey": .data(part), "WIRMessageDataTypeKey": .string(type),
                ], on: fd)
        }
    }

    private func fromTarget(_ target: String, _ inner: JSONValue, to sender: String, on fd: Int32) {
        sendJSON(
            ["method": "Target.dispatchMessageFromTarget",
             "params": ["targetId": .string(target), "message": .string(inner.description)]],
            to: sender, on: fd)
    }

    private func handle(_ message: RPCMessage, on fd: Int32) {
        lock.lock()
        received.append(message)
        lock.unlock()
        let argument = message.argument
        switch message.selector {
        case "_rpc_reportIdentifier:":
            send("_rpc_reportSetup:", ["WIRSimulatorProductVersionKey": .string("26.3")], on: fd)
            send("_rpc_reportConnectedApplicationList:", ["WIRApplicationDictionaryKey": .dictionary(applications)], on: fd)
        case "_rpc_getConnectedApplications:":
            send("_rpc_reportConnectedApplicationList:", ["WIRApplicationDictionaryKey": .dictionary(applications)], on: fd)
        case "_rpc_forwardGetListing:":
            send(
                "_rpc_applicationSentListing:",
                [
                    "WIRApplicationIdentifierKey": .string("PID:10"),
                    "WIRListingKey": .dictionary([
                        "1": .dictionary(
                            [
                                "WIRPageIdentifierKey": .integer(1), "WIRTitleKey": .string("Fixture"),
                                "WIRURLKey": .string("file:///index.html"), "WIRTypeKey": .string("WIRTypeWebPage"),
                            ].merging(pageInUseBy.map { ["WIRConnectionIdentifierKey": .string($0)] } ?? [:]) { a, _ in a })
                    ]),
                ], on: fd)
        case "_rpc_forwardSocketSetup:":
            let sender = argument["WIRSenderKey"]?.string ?? ""
            sendJSON(
                ["method": "Target.targetCreated", "params": ["targetInfo": ["targetId": "page-1", "type": "page"]]],
                to: sender, on: fd)
        case "_rpc_forwardSocketData:":
            let sender = argument["WIRSenderKey"]?.string ?? ""
            guard let data = argument["WIRSocketDataKey"]?.data, let outer = try? JSONValue.parse(data),
                let outerID = outer["id"]?.intValue, outer["method"]?.stringValue == "Target.sendMessageToTarget",
                let targetID = outer["params"]?["targetId"]?.stringValue,
                let text = outer["params"]?["message"]?.stringValue,
                let inner = try? JSONValue.parse(Data(text.utf8)), let id = inner["id"]?.intValue,
                let method = inner["method"]?.stringValue
            else { return }
            lock.lock()
            innerCommands.append((targetID, method))
            let current = target
            lock.unlock()
            sendJSON(["id": .number(Double(outerID)), "result": [:]], to: sender, on: fd)
            guard targetID == current else {
                fromTarget(targetID, ["id": .number(Double(id)), "error": ["code": -32000, "message": "stale target"]], to: sender, on: fd)
                return
            }
            switch method {
            case "Console.enable":
                fromTarget(
                    current,
                    ["method": "Console.messageAdded",
                     "params": ["message": ["source": "console-api", "level": "log", "text": "logged before attaching"]]],
                    to: sender, on: fd)
                fromTarget(current, ["id": .number(Double(id)), "result": [:]], to: sender, on: fd)
            case "Runtime.evaluate":
                let expression = inner["params"]?["expression"]?.stringValue ?? ""
                lock.lock()
                expressions.append(expression)
                lock.unlock()
                if expression == "boom()" {
                    fromTarget(current, ["id": .number(Double(id)), "result": [
                        "result": ["type": "object", "subtype": "error", "description": "ReferenceError: Can't find variable: boom"],
                        "wasThrown": true]], to: sender, on: fd)
                } else if expression.contains("console.log") {
                    fromTarget(current, ["method": "Console.messageAdded",
                        "params": ["message": ["source": "console-api", "level": "warning", "text": "live message", "line": 4]]],
                        to: sender, on: fd)
                    fromTarget(current, ["id": .number(Double(id)), "result": ["result": ["type": "undefined"]]], to: sender, on: fd)
                } else {
                    fromTarget(current, ["id": .number(Double(id)), "result": ["result": ["type": "number", "value": 2, "description": "2"]]], to: sender, on: fd)
                }
            case "DOM.getDocument":
                fromTarget(current, ["id": .number(Double(id)), "result": ["root": ["nodeId": 1, "nodeType": 9, "nodeName": "#document", "childNodeCount": 1]]], to: sender, on: fd)
            case "DOM.querySelectorAll":
                fromTarget(current, ["id": .number(Double(id)), "result": ["nodeIds": [5]]], to: sender, on: fd)
            case "DOM.getAttributes":
                fromTarget(current, ["id": .number(Double(id)), "result": ["attributes": ["id", "target"]]], to: sender, on: fd)
            case "DOM.resolveNode":
                fromTarget(current, ["id": .number(Double(id)), "result": ["object": ["objectId": "{\"injectedScriptId\":1,\"id\":7}", "type": "object"]]], to: sender, on: fd)
            case "Runtime.callFunctionOn":
                fromTarget(current, ["id": .number(Double(id)), "result": ["result": ["type": "object", "value": [
                    "nodeName": "BUTTON", "text": "Tap me", "x": 40, "y": 200, "width": 120, "height": 60,
                    "viewport": ["innerWidth": 402, "innerHeight": 700, "scrollX": 0, "scrollY": 0, "visualOffsetX": 0,
                                 "visualOffsetY": 0, "visualWidth": 402, "visualHeight": 700, "visualScale": 1,
                                 "devicePixelRatio": 3, "screenWidth": 402, "screenHeight": 874]]]]], to: sender, on: fd)
            case "Page.navigate":
                // A cross-process navigation: the old target answers, then a new one takes over.
                fromTarget(current, ["id": .number(Double(id)), "result": [:]], to: sender, on: fd)
                sendJSON(["method": "Target.targetCreated", "params": ["targetInfo": ["targetId": "page-2", "type": "page", "isProvisional": true]]], to: sender, on: fd)
                lock.lock()
                target = "page-2"
                lock.unlock()
                sendJSON(["method": "Target.didCommitProvisionalTarget", "params": ["oldTargetId": "page-1", "newTargetId": "page-2"]], to: sender, on: fd)
                sendJSON(["method": "Target.targetDestroyed", "params": ["targetId": "page-1"]], to: sender, on: fd)
            default:
                fromTarget(current, ["id": .number(Double(id)), "error": ["code": -32601, "message": .string("'\(method)' was not found")]], to: sender, on: fd)
            }
        default:
            break
        }
    }
}
