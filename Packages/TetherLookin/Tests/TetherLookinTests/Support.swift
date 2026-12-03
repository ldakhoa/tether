import Foundation
import Network
import Synchronization
@testable import TetherLookin

// Synthetic LookinServer payloads, archived the way LookinServer archives them: keyed archives
// whose objects carry LookinServer's class names. Written from the protocol's shape, not copied.

class Archivable: NSObject, NSCoding {
    let fields: [(String, Any?)]

    init(_ fields: [(String, Any?)]) {
        self.fields = fields
    }

    required init?(coder: NSCoder) { nil }

    func encode(with coder: NSCoder) {
        for (key, value) in fields {
            switch value {
            case let flag as Bool: coder.encode(flag, forKey: key)
            case let number as Int: coder.encode(number, forKey: key)
            case let number as Double: coder.encode(number, forKey: key)
            case let number as Float: coder.encode(number, forKey: key)
            default: coder.encode(value, forKey: key)
            }
        }
    }
}

final class ResponseArchive: Archivable {}
final class DisplayItemArchive: Archivable {}
final class ObjectArchive: Archivable {}
final class IvarTraceArchive: Archivable {}
final class AppInfoArchive: Archivable {}
final class HierarchyInfoArchive: Archivable {}
final class GroupArchive: Archivable {}
final class SectionArchive: Archivable {}
final class AttributeArchive: Archivable {}
final class DetailArchive: Archivable {}

enum Payload {
    static func archive(_ root: Any) -> Data {
        let archiver = NSKeyedArchiver(requiringSecureCoding: false)
        let names: [(AnyClass, String)] = [
            (ResponseArchive.self, "LookinConnectionResponseAttachment"),
            (DisplayItemArchive.self, "LookinDisplayItem"),
            (ObjectArchive.self, "LookinObject"),
            (IvarTraceArchive.self, "LookinIvarTrace"),
            (AppInfoArchive.self, "LookinAppInfo"),
            (HierarchyInfoArchive.self, "LookinHierarchyInfo"),
            (GroupArchive.self, "LookinAttributesGroup"),
            (SectionArchive.self, "LookinAttributesSection"),
            (AttributeArchive.self, "LookinAttribute"),
            (DetailArchive.self, "LookinDisplayItemDetail"),
        ]
        for (type, name): (AnyClass, String) in names { archiver.setClassName(name, for: type) }
        archiver.encode(root, forKey: NSKeyedArchiveRootObjectKey)
        archiver.finishEncoding()
        return archiver.encodedData
    }

    static func response(
        _ data: Any?, version: Int = 7, background: Bool = false, error: NSError? = nil
    ) -> Data {
        archive(
            ResponseArchive([
                ("0", data), ("1", 0), ("lookinServerVersion", version), ("appIsInBackground", background),
                ("error", error), ("dataTotalCount", 0), ("currentDataCount", 0),
            ]))
    }

    static func error(_ code: Int, _ message: String) -> NSError {
        NSError(domain: "LookinServer", code: code, userInfo: [NSLocalizedDescriptionKey: message])
    }

    static func object(_ oid: Int, _ classes: [String], ivar: (host: String, name: String)? = nil, trace: String? = nil)
        -> ObjectArchive
    {
        var fields: [(String, Any?)] = [
            ("oid", oid), ("memoryAddress", "0x\(String(oid, radix: 16))"), ("classChainList", classes),
        ]
        if let ivar {
            fields.append(
                ("ivarTraces", [IvarTraceArchive([("relation", "ivar"), ("hostClassName", ivar.host), ("ivarName", ivar.name)])]))
        }
        if let trace { fields.append(("specialTrace", trace)) }
        return ObjectArchive(fields)
    }

    static func rect(_ x: Double, _ y: Double, _ width: Double, _ height: Double) -> String {
        "{{\(x), \(y)}, {\(width), \(height)}}"
    }

    static func item(
        view: Int?, layer: Int, classes: [String], frame: String, bounds: String? = nil, hidden: Bool = false,
        alpha: Float = 1, controller: ObjectArchive? = nil, ivar: (host: String, name: String)? = nil,
        subitems: [DisplayItemArchive] = []
    ) -> DisplayItemArchive {
        var fields: [(String, Any?)] = [
            ("layerObject", object(layer, ["CALayer", "NSObject"])), ("frame", frame),
            ("bounds", bounds ?? frame), ("hidden", hidden), ("alpha", alpha), ("subitems", subitems),
            ("shouldCaptureImage", true), ("backgroundColor", [1.0, 0.0, 0.0, 1.0]),
        ]
        if let view { fields.append(("viewObject", object(view, classes, ivar: ivar))) }
        if let controller { fields.append(("hostViewControllerObject", controller)) }
        return DisplayItemArchive(fields)
    }

    static func appInfo(screenshot: Data? = nil) -> AppInfoArchive {
        AppInfoArchive([
            ("2", screenshot), ("3", "iPhone 17"), ("4", "26.3"), ("5", "Fixture"), ("6", 402.0), ("7", 874.0),
            ("8", 0), ("appBundleIdentifier", "dev.tether.fixture"), ("serverVersion", 7),
            ("serverReadableVersion", "1.2.8"), ("screenScale", 3.0),
        ])
    }

    /// A window with a controller's view holding a label and a hidden button.
    static func hierarchy() -> HierarchyInfoArchive {
        let label = item(
            view: 30, layer: 31, classes: ["UILabel", "UIView", "UIResponder", "NSObject"],
            frame: rect(16, 100, 200, 21), ivar: ("ViewController", "titleLabel"))
        let button = item(
            view: 40, layer: 41, classes: ["UIButton", "UIControl", "UIView", "UIResponder", "NSObject"],
            frame: rect(16, 140, 0, 0), hidden: true)
        let root = item(
            view: 20, layer: 21, classes: ["UIView", "UIResponder", "NSObject"], frame: rect(0, 0, 402, 874),
            bounds: rect(0, 50, 402, 874),
            controller: object(10, ["ViewController", "UIViewController", "UIResponder", "NSObject"]),
            subitems: [label, button])
        let window = item(
            view: 1, layer: 2, classes: ["UIWindow", "UIView", "UIResponder", "NSObject"], frame: rect(0, 0, 402, 874),
            subitems: [root])
        return HierarchyInfoArchive([("1", [window]), ("2", appInfo()), ("serverVersion", 7)])
    }

    static func attributeGroups() -> [GroupArchive] {
        func attribute(_ identifier: String, _ type: Int, _ value: Any?) -> AttributeArchive {
            AttributeArchive([("identifier", identifier), ("attrType", type), ("value", value)])
        }
        return [
            GroupArchive([
                ("identifier", "l"),
                ("attrSections", [
                    SectionArchive([
                        ("identifier", "l_f"),
                        ("attributes", [attribute("l_f_f", 20, NSValue(rect: NSRect(x: 16, y: 100, width: 200, height: 21)))]),
                    ])
                ]),
            ]),
            GroupArchive([
                ("identifier", "vl"),
                ("attrSections", [
                    SectionArchive([("identifier", "vl_v"), ("attributes", [attribute("vl_v_h", 14, false), attribute("vl_v_o", 12, 0.5)])]),
                    SectionArchive([("identifier", "vl_b"), ("attributes", [attribute("vl_b_b", 27, [0.0, 0.5, 1.0, 1.0])])]),
                ]),
            ]),
            GroupArchive([
                ("identifier", "lb"),
                ("attrSections", [SectionArchive([("identifier", "lb_t"), ("attributes", [attribute("lb_t_t", 24, "Hello")])])]),
            ]),
        ]
    }

    /// A 2×3 PNG header followed by filler: enough for size parsing.
    static let png: Data = {
        var bytes: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52]
        bytes += [0, 0, 0, 2, 0, 0, 0, 3, 8, 6, 0, 0, 0]
        return Data(bytes)
    }()
}

/// A request the fake server received.
struct ReceivedRequest: Sendable {
    var type: UInt32
    var data: ArchiveValue
}

enum Reply: Sendable {
    case respond(Data)
    /// Never answer.
    case ignore
    case close
}

/// A LookinServer stand-in on a loopback port.
final class FakeLookinServer: Sendable {
    let listener: NWListener
    private let queue = DispatchQueue(label: "fake-lookin-server")
    private let handler: @Sendable (ReceivedRequest) -> Reply
    private let received = Mutex<[ReceivedRequest]>([])
    private let connections = Mutex<[NWConnection]>([])

    var requests: [ReceivedRequest] { received.withLock { $0 } }

    init(handler: @escaping @Sendable (ReceivedRequest) -> Reply) throws {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = NWEndpoint.hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: parameters)
        self.handler = handler
    }

    /// Starts listening and returns the port.
    func start() async throws -> UInt16 {
        listener.newConnectionHandler = { [weak self] connection in self?.accept(connection) }
        let started = Mutex(false)
        return try await withCheckedThrowingContinuation { continuation in
            listener.stateUpdateHandler = { [listener] state in
                let resume = started.withLock { done -> Bool in
                    if done { return false }
                    switch state {
                    case .ready, .failed: done = true
                    default: break
                    }
                    return done
                }
                guard resume else { return }
                if case .failed(let error) = state {
                    continuation.resume(throwing: error)
                } else {
                    continuation.resume(returning: listener.port?.rawValue ?? 0)
                }
            }
            listener.start(queue: queue)
        }
    }

    func stop() {
        listener.cancel()
        connections.withLock { $0.forEach { $0.cancel() } }
    }

    private func accept(_ connection: NWConnection) {
        connections.withLock { $0.append(connection) }
        connection.start(queue: queue)
        receive(connection, buffer: Data())
    }

    private func receive(_ connection: NWConnection, buffer: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 20) { [weak self] data, _, complete, error in
            guard let self else { return }
            var buffer = buffer
            if let data { buffer.append(data) }
            guard let frames = try? Frame.parse(&buffer) else { return connection.cancel() }
            for frame in frames {
                let attachment = (try? KeyedArchiveReader.decode(frame.payload)) ?? .null
                let request = ReceivedRequest(type: frame.type, data: attachment["0"] ?? attachment)
                received.withLock { $0.append(request) }
                switch handler(request) {
                case .respond(let payload):
                    connection.send(
                        content: Frame(type: frame.type, tag: frame.tag, payload: payload).encoded(),
                        completion: .idempotent)
                case .ignore:
                    break
                case .close:
                    connection.cancel()
                    return
                }
            }
            if complete || error != nil { return connection.cancel() }
            receive(connection, buffer: buffer)
        }
    }
}

/// Reports fixed listeners.
struct FixedScanner: LookinListenerScanner {
    var listeners: [LookinListener]

    func listeners(on ports: ClosedRange<UInt16>) -> [LookinListener] { listeners }
}
