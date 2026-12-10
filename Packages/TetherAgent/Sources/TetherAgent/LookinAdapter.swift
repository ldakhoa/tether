import CoreGraphics
import Foundation
internal import TetherCoreFFI
import TetherLookin

/// A `LookinService` (normally the app's shared `LookinClient`) as the core's Lookin host, for
/// the `lookin_*` tools.
final class LookinAdapter: FfiLookinHost {
    private let service: any LookinService

    init(_ service: any LookinService) {
        self.service = service
    }

    func apps(deviceId: String, physical: Bool) async throws -> [FfiLookinApp] {
        let device = LookinDevice(id: deviceId, kind: physical ? .physical : .simulator)
        return try await lookin { try await service.apps(on: device).map(FfiLookinApp.init) }
    }

    func hierarchy(app: FfiLookinApp) async throws -> [FfiLookinNode] {
        try await lookin { Self.flatten(try await service.hierarchy(of: app.lookinApp)) }
    }

    func attributes(app: FfiLookinApp, layerOid: UInt64) async throws -> [FfiLookinAttribute] {
        try await lookin { Self.flatten(try await service.attributes(of: app.lookinApp, layerOID: layerOid)) }
    }

    func image(app: FfiLookinApp, layerOid: UInt64?, withSublayers: Bool) async throws -> FfiLookinImage {
        try await lookin {
            let image =
                if let layerOid {
                    try await service.image(
                        of: app.lookinApp, layerOID: layerOid, scope: withSublayers ? .withSublayers : .layerOnly)
                } else {
                    try await service.screenshot(of: app.lookinApp)
                }
            return FfiLookinImage(
                png: image.png, pixelWidth: UInt32(clamping: image.pixelWidth),
                pixelHeight: UInt32(clamping: image.pixelHeight))
        }
    }

    func read(app: FfiLookinApp, requests: [FfiLookinPropertyRequest]) async throws -> [String?] {
        try await lookin {
            try await service.read(
                requests.map { LookinPropertyRequest(oid: $0.oid, property: LookinReadableProperty($0.property)) },
                in: app.lookinApp)
        }
    }

    func modify(app: FfiLookinApp, change: FfiLookinChange) async throws -> [FfiLookinAttribute] {
        try await lookin {
            let modification = LookinModification(
                targetOID: change.targetOid, setter: change.setter,
                type: LookinAttributeType(rawValue: Int(change.attrType)), value: LookinValue(change.value))
            return Self.flatten(try await service.modify(modification, in: app.lookinApp).attributes)
        }
    }

    // MARK: Conversions

    /// Depth-first, parents before children, each with its parent's index.
    static func flatten(_ hierarchy: LookinHierarchy) -> [FfiLookinNode] {
        var nodes: [FfiLookinNode] = []
        func visit(_ node: LookinViewNode, parent: UInt32?) {
            let index = UInt32(nodes.count)
            nodes.append(
                FfiLookinNode(
                    parent: parent, viewOid: node.viewOID, layerOid: node.layerOID, className: node.className,
                    classChain: node.classChain, frame: FfiRect(node.frame), bounds: FfiRect(node.bounds),
                    hidden: node.isHidden, alpha: node.alpha, isKeyWindow: node.isKeyWindow,
                    viewController: node.viewController?.className, ivarNames: node.ivarNames,
                    specialTrace: node.specialTrace, customTitle: node.customTitle,
                    backgroundAlpha: node.backgroundColor?.alpha, canCaptureImage: node.canCaptureImage))
            for child in node.children { visit(child, parent: index) }
        }
        for window in hierarchy.windows { visit(window, parent: nil) }
        return nodes
    }

    static func flatten(_ groups: [LookinAttributeGroup]) -> [FfiLookinAttribute] {
        groups.flatMap { group in
            group.sections.flatMap { section in
                section.attributes.map { attribute in
                    FfiLookinAttribute(
                        group: group.identifier, section: section.identifier, identifier: attribute.identifier,
                        title: attribute.title ?? group.title, attrType: Int64(attribute.type.rawValue),
                        value: FfiLookinValue(attribute.value))
                }
            }
        }
    }
}

/// Runs a service call, turning what it throws into the error the core understands.
private func lookin<T>(_ body: () async throws -> T) async throws -> T {
    do {
        return try await body()
    } catch let error as LookinError {
        let message = error.localizedDescription
        switch error {
        case .noServer: throw FfiLookinError.NoServer(message: message)
        case .appNotFound: throw FfiLookinError.AppNotFound(message: message)
        case .appInBackground: throw FfiLookinError.Background(message: message)
        case .versionMismatch: throw FfiLookinError.VersionMismatch(message: message)
        case .timedOut: throw FfiLookinError.Timeout(message: message)
        case .objectNotFound: throw FfiLookinError.ObjectNotFound(message: message)
        case .disconnected: throw FfiLookinError.Disconnected(message: message)
        case .unsupportedDevice, .unsupportedValue: throw FfiLookinError.Unsupported(message: message)
        case .server, .malformedResponse: throw FfiLookinError.Failed(message: message)
        }
    } catch is CancellationError {
        throw FfiLookinError.Cancelled
    } catch let error as FfiLookinError {
        throw error
    } catch {
        throw FfiLookinError.Failed(message: error.localizedDescription)
    }
}

extension FfiLookinApp {
    init(_ app: LookinApp) {
        self.init(
            deviceId: app.device.id, physical: app.device.kind == .physical, port: app.port,
            processId: app.processID, bundleId: app.bundleIdentifier, name: app.name,
            serverVersion: app.serverVersion, protocolVersion: Int64(app.protocolVersion),
            supported: LookinProtocol.supportedVersions.contains(app.protocolVersion),
            inBackground: app.isInBackground, screenWidth: app.screenSize.map { Double($0.width) },
            screenHeight: app.screenSize.map { Double($0.height) })
    }

    var lookinApp: LookinApp {
        LookinApp(
            device: LookinDevice(id: deviceId, kind: physical ? .physical : .simulator), port: port,
            processID: processId, bundleIdentifier: bundleId, name: name, serverVersion: serverVersion,
            protocolVersion: Int(protocolVersion), isInBackground: inBackground)
    }
}

extension FfiRect {
    init(_ rect: CGRect) {
        self.init(x: rect.minX, y: rect.minY, width: rect.width, height: rect.height)
    }
}

extension FfiLookinValue {
    init(_ value: LookinValue) {
        switch value {
        case .none: self = .none
        case .bool(let flag): self = .bool(value: flag)
        case .integer(let number): self = .integer(value: number)
        case .number(let number): self = .number(value: number)
        case .string(let text): self = .text(value: text)
        case .color(let c): self = .color(red: c.red, green: c.green, blue: c.blue, alpha: c.alpha)
        case .rect(let rect): self = .rect(value: FfiRect(rect))
        case .point(let point): self = .point(x: point.x, y: point.y)
        case .size(let size): self = .size(width: size.width, height: size.height)
        case .insets(let top, let left, let bottom, let right):
            self = .insets(top: top, left: left, bottom: bottom, right: right)
        case .list, .map, .data, .other: self = .description(value: value.summary)
        }
    }
}

extension LookinValue {
    init(_ value: FfiLookinValue) {
        switch value {
        case .none: self = .none
        case .bool(let flag): self = .bool(flag)
        case .integer(let number): self = .integer(number)
        case .number(let number): self = .number(number)
        case .text(let text): self = .string(text)
        case .color(let red, let green, let blue, let alpha):
            self = .color(LookinColor(red: red, green: green, blue: blue, alpha: alpha))
        case .rect(let rect): self = .rect(CGRect(x: rect.x, y: rect.y, width: rect.width, height: rect.height))
        case .point(let x, let y): self = .point(CGPoint(x: x, y: y))
        case .size(let width, let height): self = .size(CGSize(width: width, height: height))
        case .insets(let top, let left, let bottom, let right):
            self = .insets(top: top, left: left, bottom: bottom, right: right)
        case .description(let text): self = .other(text)
        }
    }
}

extension LookinReadableProperty {
    init(_ property: FfiLookinProperty) {
        self =
            switch property {
            case .text: .text
            case .currentTitle: .currentTitle
            case .placeholder: .placeholder
            case .accessibilityIdentifier: .accessibilityIdentifier
            case .accessibilityLabel: .accessibilityLabel
            case .isSecureTextEntry: .isSecureTextEntry
            }
    }
}
