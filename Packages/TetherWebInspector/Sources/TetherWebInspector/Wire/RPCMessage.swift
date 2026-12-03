import Foundation

/// A value from the property lists the web inspector service exchanges. They hold only strings,
/// numbers, booleans, data, arrays and dictionaries.
public enum PlistItem: Hashable, Sendable {
    case string(String)
    case integer(Int)
    case real(Double)
    case bool(Bool)
    case data(Data)
    case date(Date)
    case array([PlistItem])
    case dictionary([String: PlistItem])

    init(_ object: Any) throws {
        switch object {
        case let value as String: self = .string(value)
        case let value as Data: self = .data(value)
        case let value as Date: self = .date(value)
        case let value as NSNumber:
            // Property list booleans come back as the CFBoolean singletons.
            if CFGetTypeID(value) == CFBooleanGetTypeID() {
                self = .bool(value.boolValue)
            } else if CFNumberIsFloatType(value) {
                self = .real(value.doubleValue)
            } else {
                self = .integer(value.intValue)
            }
        case let value as [Any]: self = .array(try value.map(PlistItem.init))
        case let value as [String: Any]: self = .dictionary(try value.mapValues(PlistItem.init))
        default: throw WireError("unexpected property list value \(type(of: object))")
        }
    }

    var object: Any {
        switch self {
        case .string(let value): value
        case .integer(let value): value
        case .real(let value): value
        case .bool(let value): value
        case .data(let value): value
        case .date(let value): value
        case .array(let value): value.map(\.object)
        case .dictionary(let value): value.mapValues(\.object)
        }
    }

    public subscript(key: String) -> PlistItem? {
        if case .dictionary(let entries) = self { entries[key] } else { nil }
    }

    public var string: String? { if case .string(let value) = self { value } else { nil } }
    public var integer: Int? {
        switch self {
        case .integer(let value): value
        // Some ids arrive as strings of digits (listing keys); accept both.
        case .string(let value): Int(value)
        default: nil
        }
    }
    public var bool: Bool? {
        switch self {
        case .bool(let value): value
        case .integer(let value): value != 0
        default: nil
        }
    }
    public var data: Data? { if case .data(let value) = self { value } else { nil } }
    public var dictionary: [String: PlistItem]? { if case .dictionary(let value) = self { value } else { nil } }
}

struct WireError: Error, CustomStringConvertible, Equatable {
    var description: String
    init(_ description: String) { self.description = description }
}

/// One message on the web inspector socket: a dictionary with a `__selector` naming an `_rpc_…`
/// method and an `__argument` dictionary.
public struct RPCMessage: Hashable, Sendable {
    public var selector: String
    public var argument: [String: PlistItem]

    public init(selector: String, argument: [String: PlistItem]) {
        self.selector = selector
        self.argument = argument
    }

    /// The binary property list of the message, without the length prefix.
    func plist() throws -> Data {
        let root: [String: Any] = ["__selector": selector, "__argument": argument.mapValues(\.object)]
        return try PropertyListSerialization.data(fromPropertyList: root, format: .binary, options: 0)
    }

    init(plist data: Data) throws {
        let object = try PropertyListSerialization.propertyList(from: data, format: nil)
        guard case .dictionary(let root) = try PlistItem(object), let selector = root["__selector"]?.string else {
            throw WireError("message without a selector")
        }
        self.selector = selector
        self.argument = root["__argument"]?.dictionary ?? [:]
    }

    /// The message as it goes on the socket: a 4-byte big-endian length, then the property list.
    public func framed() throws -> Data {
        let body = try plist()
        var length = UInt32(body.count).bigEndian
        var frame = Data(bytes: &length, count: 4)
        frame.append(body)
        return frame
    }

    /// Takes every whole frame off the front of `buffer` and decodes it.
    static func parse(_ buffer: inout Data, maximumLength: Int = 64 << 20) throws -> [RPCMessage] {
        var messages: [RPCMessage] = []
        while buffer.count >= 4 {
            let start = buffer.startIndex
            let length = buffer[start..<(start + 4)].reduce(0) { $0 << 8 | Int($1) }
            guard length <= maximumLength else { throw WireError("frame of \(length) bytes") }
            guard buffer.count >= 4 + length else { break }
            let body = buffer[(start + 4)..<(start + 4 + length)]
            buffer.removeSubrange(start..<(start + 4 + length))
            messages.append(try RPCMessage(plist: Data(body)))
        }
        if buffer.isEmpty { buffer = Data() }
        return messages
    }
}

/// The dictionary keys the service uses.
enum WIRKey {
    static let connectionIdentifier = "WIRConnectionIdentifierKey"
    static let applicationIdentifier = "WIRApplicationIdentifierKey"
    static let applicationBundleIdentifier = "WIRApplicationBundleIdentifierKey"
    static let applicationName = "WIRApplicationNameKey"
    static let applicationDictionary = "WIRApplicationDictionaryKey"
    static let isApplicationProxy = "WIRIsApplicationProxyKey"
    static let isApplicationActive = "WIRIsApplicationActiveKey"
    static let isApplicationReady = "WIRIsApplicationReadyKey"
    static let hostApplicationIdentifier = "WIRHostApplicationIdentifierKey"
    static let automationAvailability = "WIRAutomationAvailabilityKey"
    static let listing = "WIRListingKey"
    static let pageIdentifier = "WIRPageIdentifierKey"
    static let title = "WIRTitleKey"
    static let url = "WIRURLKey"
    static let type = "WIRTypeKey"
    static let overrideName = "WIROverrideNameKey"
    static let sender = "WIRSenderKey"
    static let destination = "WIRDestinationKey"
    static let socketData = "WIRSocketDataKey"
    static let messageData = "WIRMessageDataKey"
    /// `WIRMessageDataTypeFull`, or `WIRMessageDataTypeChunk` for each part of a split message
    /// and `WIRMessageDataTypeFinalChunk` for its last part.
    static let messageDataType = "WIRMessageDataTypeKey"
    static let automaticallyPause = "WIRAutomaticallyPause"
    static let indicateEnabled = "WIRIndicateEnabledKey"
    static let simulatorName = "WIRSimulatorNameKey"
    static let simulatorBuild = "WIRSimulatorBuildKey"
    static let simulatorProductVersion = "WIRSimulatorProductVersionKey"
}

/// Messages this client sends.
enum OutboundMessage: Equatable, Sendable {
    /// Introduces the client; the service answers with `_rpc_reportSetup:` and the application list.
    case reportIdentifier(connection: String)
    case getConnectedApplications(connection: String)
    /// Asks one application for its pages; it answers with `_rpc_applicationSentListing:`.
    case getListing(connection: String, application: String)
    /// Attaches to a page. `sender` names this session in the page's replies.
    case socketSetup(connection: String, application: String, page: Int, sender: String)
    /// One inspector protocol message (JSON) to the page.
    case socketData(connection: String, application: String, page: Int, sender: String, json: Data)
    case didClose(connection: String, application: String, page: Int, sender: String)
    /// Shows or hides the highlight the device draws over the page's web view.
    case indicateWebView(connection: String, application: String, page: Int, enabled: Bool)

    var rpc: RPCMessage {
        switch self {
        case .reportIdentifier(let connection):
            RPCMessage(selector: "_rpc_reportIdentifier:", argument: [WIRKey.connectionIdentifier: .string(connection)])
        case .getConnectedApplications(let connection):
            RPCMessage(
                selector: "_rpc_getConnectedApplications:",
                argument: [WIRKey.connectionIdentifier: .string(connection)])
        case .getListing(let connection, let application):
            RPCMessage(
                selector: "_rpc_forwardGetListing:",
                argument: [
                    WIRKey.connectionIdentifier: .string(connection),
                    WIRKey.applicationIdentifier: .string(application),
                ])
        case .socketSetup(let connection, let application, let page, let sender):
            RPCMessage(
                selector: "_rpc_forwardSocketSetup:",
                argument: [
                    WIRKey.connectionIdentifier: .string(connection),
                    WIRKey.applicationIdentifier: .string(application),
                    WIRKey.pageIdentifier: .integer(page),
                    WIRKey.sender: .string(sender),
                    WIRKey.automaticallyPause: .bool(false),
                ])
        case .socketData(let connection, let application, let page, let sender, let json):
            RPCMessage(
                selector: "_rpc_forwardSocketData:",
                argument: [
                    WIRKey.connectionIdentifier: .string(connection),
                    WIRKey.applicationIdentifier: .string(application),
                    WIRKey.pageIdentifier: .integer(page),
                    WIRKey.sender: .string(sender),
                    WIRKey.socketData: .data(json),
                ])
        case .didClose(let connection, let application, let page, let sender):
            RPCMessage(
                selector: "_rpc_forwardDidClose:",
                argument: [
                    WIRKey.connectionIdentifier: .string(connection),
                    WIRKey.applicationIdentifier: .string(application),
                    WIRKey.pageIdentifier: .integer(page),
                    WIRKey.sender: .string(sender),
                ])
        case .indicateWebView(let connection, let application, let page, let enabled):
            RPCMessage(
                selector: "_rpc_forwardIndicateWebView:",
                argument: [
                    WIRKey.connectionIdentifier: .string(connection),
                    WIRKey.applicationIdentifier: .string(application),
                    WIRKey.pageIdentifier: .integer(page),
                    WIRKey.indicateEnabled: .bool(enabled),
                ])
        }
    }
}

/// Messages the service sends, decoded.
enum InboundMessage: Equatable, Sendable {
    case setup(WebInspectorHostInfo)
    case applicationList([WebInspectorApplicationRecord])
    case applicationConnected(WebInspectorApplicationRecord)
    case applicationUpdated(WebInspectorApplicationRecord)
    case applicationDisconnected(String)
    case listing(application: String, pages: [WebInspectorPageRecord])
    /// Inspector protocol JSON from a page to the session named `destination`.
    case data(application: String, destination: String, json: Data)
    /// Part of a message too large for one frame; `RWIConnection` joins the parts into `.data`.
    case dataChunk(application: String, destination: String, part: Data, isFinal: Bool)
    case other(selector: String)

    init(_ message: RPCMessage) {
        let argument = message.argument
        switch message.selector {
        case "_rpc_reportSetup:":
            self = .setup(
                WebInspectorHostInfo(
                    simulatorName: argument[WIRKey.simulatorName]?.string,
                    simulatorBuild: argument[WIRKey.simulatorBuild]?.string,
                    productVersion: argument[WIRKey.simulatorProductVersion]?.string))
        case "_rpc_reportConnectedApplicationList:":
            let apps = argument[WIRKey.applicationDictionary]?.dictionary ?? [:]
            self = .applicationList(
                apps.compactMap { key, value in WebInspectorApplicationRecord(value, fallbackIdentifier: key) }
                    .sorted { $0.identifier < $1.identifier })
        case "_rpc_applicationConnected:", "_rpc_applicationUpdated:":
            if let record = WebInspectorApplicationRecord(.dictionary(argument), fallbackIdentifier: nil) {
                self =
                    message.selector == "_rpc_applicationConnected:"
                    ? .applicationConnected(record) : .applicationUpdated(record)
            } else {
                self = .other(selector: message.selector)
            }
        case "_rpc_applicationDisconnected:":
            if let identifier = argument[WIRKey.applicationIdentifier]?.string {
                self = .applicationDisconnected(identifier)
            } else {
                self = .other(selector: message.selector)
            }
        case "_rpc_applicationSentListing:":
            guard let application = argument[WIRKey.applicationIdentifier]?.string else {
                self = .other(selector: message.selector)
                return
            }
            let listing = argument[WIRKey.listing]?.dictionary ?? [:]
            self = .listing(
                application: application,
                pages: listing.compactMap { key, value in WebInspectorPageRecord(value, fallbackIdentifier: Int(key)) }
                    .sorted { $0.identifier < $1.identifier })
        case "_rpc_applicationSentData:":
            guard let application = argument[WIRKey.applicationIdentifier]?.string,
                let destination = argument[WIRKey.destination]?.string,
                let json = argument[WIRKey.messageData]?.data
            else {
                self = .other(selector: message.selector)
                return
            }
            switch argument[WIRKey.messageDataType]?.string {
            case "WIRMessageDataTypeChunk":
                self = .dataChunk(application: application, destination: destination, part: json, isFinal: false)
            case "WIRMessageDataTypeFinalChunk":
                self = .dataChunk(application: application, destination: destination, part: json, isFinal: true)
            default:
                self = .data(application: application, destination: destination, json: json)
            }
        default:
            self = .other(selector: message.selector)
        }
    }
}

/// What the service says about itself in `_rpc_reportSetup:` (sent by some services; the
/// simulator's sends `_rpc_reportCurrentState:` instead).
public struct WebInspectorHostInfo: Hashable, Sendable {
    public var simulatorName: String?
    public var simulatorBuild: String?
    public var productVersion: String?

    public init(simulatorName: String? = nil, simulatorBuild: String? = nil, productVersion: String? = nil) {
        self.simulatorName = simulatorName
        self.simulatorBuild = simulatorBuild
        self.productVersion = productVersion
    }
}

/// An application entry as the service reports it.
public struct WebInspectorApplicationRecord: Hashable, Sendable {
    /// `PID:<pid>`.
    public var identifier: String
    public var bundleIdentifier: String?
    public var name: String?
    /// A helper process (a web content process) that serves pages for `hostIdentifier`.
    public var isProxy: Bool
    /// `WIRIsApplicationActiveKey`: 0 in the background, 1 active, 2 active and frontmost (the
    /// foreground app on a simulator).
    public var activeState: Int
    public var isReady: Bool
    public var hostIdentifier: String?

    public init(
        identifier: String, bundleIdentifier: String? = nil, name: String? = nil, isProxy: Bool = false,
        activeState: Int = 2, isReady: Bool = true, hostIdentifier: String? = nil
    ) {
        self.identifier = identifier
        self.bundleIdentifier = bundleIdentifier
        self.name = name
        self.isProxy = isProxy
        self.activeState = activeState
        self.isReady = isReady
        self.hostIdentifier = hostIdentifier
    }

    init?(_ item: PlistItem, fallbackIdentifier: String?) {
        guard let identifier = item[WIRKey.applicationIdentifier]?.string ?? fallbackIdentifier else { return nil }
        self.identifier = identifier
        bundleIdentifier = item[WIRKey.applicationBundleIdentifier]?.string
        name = item[WIRKey.applicationName]?.string
        isProxy = item[WIRKey.isApplicationProxy]?.bool ?? false
        // An integer (0, 1 or 2); older services sent a boolean.
        switch item[WIRKey.isApplicationActive] {
        case .integer(let value)?: activeState = value
        case .bool(let value)?: activeState = value ? 2 : 0
        default: activeState = 2
        }
        isReady = item[WIRKey.isApplicationReady]?.bool ?? true
        hostIdentifier = item[WIRKey.hostApplicationIdentifier]?.string
    }
}

/// A page entry as an application lists it.
public struct WebInspectorPageRecord: Hashable, Sendable {
    public var identifier: Int
    public var title: String?
    public var url: String?
    /// `WIRTypeWebPage`, `WIRTypeWeb`, `WIRTypeJavaScript`, `WIRTypeServiceWorker`, `WIRTypeAutomation`…
    public var type: String?
    /// Set while another client is attached to the page.
    public var connectionIdentifier: String?
    public var overrideName: String?

    public init(
        identifier: Int, title: String? = nil, url: String? = nil, type: String? = nil,
        connectionIdentifier: String? = nil, overrideName: String? = nil
    ) {
        self.identifier = identifier
        self.title = title
        self.url = url
        self.type = type
        self.connectionIdentifier = connectionIdentifier
        self.overrideName = overrideName
    }

    init?(_ item: PlistItem, fallbackIdentifier: Int?) {
        guard let identifier = item[WIRKey.pageIdentifier]?.integer ?? fallbackIdentifier else { return nil }
        self.identifier = identifier
        title = item[WIRKey.title]?.string
        url = item[WIRKey.url]?.string
        type = item[WIRKey.type]?.string
        connectionIdentifier = item[WIRKey.connectionIdentifier]?.string
        overrideName = item[WIRKey.overrideName]?.string
    }
}
