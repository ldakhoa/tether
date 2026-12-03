import CoreGraphics
import Foundation

/// The envelope of every response: `LookinConnectionResponseAttachment`.
struct ResponseEnvelope: Sendable {
    var data: ArchiveValue
    var protocolVersion: Int
    var error: ServerError?
    /// For responses that come in several frames: how many items in all, and in this frame.
    var totalCount: Int
    var currentCount: Int
    var appIsInBackground: Bool

    struct ServerError: Equatable, Sendable {
        var code: Int
        var domain: String
        var message: String
    }

    init(payload: Data) throws {
        let root = try KeyedArchiveReader.decode(payload)
        guard let object = root.object else {
            throw LookinError.malformedResponse("the response is not an object")
        }
        data = object["0"] ?? .null
        protocolVersion = Int(object["lookinServerVersion"]?.int64 ?? 0)
        totalCount = Int(object["dataTotalCount"]?.int64 ?? 0)
        currentCount = Int(object["currentDataCount"]?.int64 ?? 0)
        appIsInBackground = object["appIsInBackground"]?.bool ?? false
        if let error = object["error"]?.object {
            let info = error["NSUserInfo"]
            let description = info?["NSLocalizedDescription"]?.string
            let suggestion = info?["NSLocalizedRecoverySuggestion"]?.string
            let message = [description, suggestion].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " ")
            self.error = ServerError(
                code: Int(error["NSCode"]?.int64 ?? 0), domain: error["NSDomain"]?.string ?? "",
                message: message.isEmpty ? "error \(error["NSCode"]?.int64 ?? 0)" : message)
        } else {
            error = nil
        }
    }
}

enum Decode {
    static func oid(_ value: ArchiveValue?) -> UInt64? {
        guard let number = value?.int64, number > 0 else { return nil }
        return UInt64(number)
    }

    /// `{{x, y}, {w, h}}`, as `encodeCGRect(_:forKey:)` writes it.
    static func rect(_ value: ArchiveValue?) -> CGRect? {
        switch value {
        case .string(let text)?: return rect(text)
        case .object(let object)?: return nsValue(object).flatMap { if case .rect(let r) = $0 { r } else { nil } }
        default: return nil
        }
    }

    static func rect(_ text: String) -> CGRect? {
        let numbers = numbers(in: text)
        guard numbers.count == 4 else { return nil }
        return CGRect(x: numbers[0], y: numbers[1], width: numbers[2], height: numbers[3])
    }

    /// The numbers in a string such as `{{1, 2.5}, {3, -4e-05}}`.
    static func numbers(in text: String) -> [Double] {
        var result: [Double] = []
        var current = ""
        for character in text {
            if character.isNumber || "+-.eE".contains(character) {
                current.append(character)
            } else if !current.isEmpty {
                if let number = Double(current) { result.append(number) }
                current = ""
            }
        }
        if let number = Double(current) { result.append(number) }
        return result
    }

    static func color(_ value: ArchiveValue?) -> LookinColor? {
        guard let components = value?.array, components.count == 4 else { return nil }
        let numbers = components.compactMap(\.double)
        guard numbers.count == 4 else { return nil }
        return LookinColor(red: numbers[0], green: numbers[1], blue: numbers[2], alpha: numbers[3])
    }

    /// An archived `NSValue` holding a geometry struct. UIKit writes them as strings.
    static func nsValue(_ object: ArchivedObject) -> LookinValue? {
        guard object.className == "NSValue" || object.classChain.contains("NSValue") else { return nil }
        for (key, value) in object.fields {
            guard let text = value.string else { continue }
            let numbers = numbers(in: text)
            switch key {
            case "NS.rectval" where numbers.count == 4:
                return .rect(CGRect(x: numbers[0], y: numbers[1], width: numbers[2], height: numbers[3]))
            case "NS.pointval" where numbers.count == 2:
                return .point(CGPoint(x: numbers[0], y: numbers[1]))
            case "NS.sizeval" where numbers.count == 2:
                return .size(CGSize(width: numbers[0], height: numbers[1]))
            case "NS.edgeval" where numbers.count == 4, "NS.insetsval" where numbers.count == 4:
                return .insets(top: numbers[0], left: numbers[1], bottom: numbers[2], right: numbers[3])
            default:
                continue
            }
        }
        let text = object.fields.values.compactMap(\.string).first
        return .other(text ?? "NSValue")
    }

    /// Any archived value as a `LookinValue`.
    static func value(_ value: ArchiveValue) -> LookinValue {
        switch value {
        case .null: return .none
        case .bool(let flag): return .bool(flag)
        case .integer(let number): return .integer(number)
        case .real(let number): return .number(number)
        case .string(let text): return .string(text)
        case .data(let bytes): return .data(bytes)
        case .date(let time): return .other(Date(timeIntervalSinceReferenceDate: time).formatted(.iso8601))
        case .array(let items): return .list(items.map(Self.value))
        case .dictionary(let entries): return .map(entries.mapValues(Self.value))
        case .object(let object):
            if let geometry = nsValue(object) { return geometry }
            return .map(object.fields.mapValues(Self.value).merging(["class": .string(object.className)]) { a, _ in a })
        }
    }

    /// An attribute's value, read the way its type says.
    static func attributeValue(_ raw: ArchiveValue, type: LookinAttributeType) -> LookinValue {
        switch type {
        case .color:
            if let color = color(raw) { return .color(color) }
        case .bool:
            if let flag = raw.bool { return .bool(flag) }
        case _ where type.isInteger:
            if let number = raw.int64 { return .integer(number) }
        case .float, .double:
            if let number = raw.double { return .number(number) }
        default:
            break
        }
        return value(raw)
    }

    static func attributeGroups(_ value: ArchiveValue) -> [LookinAttributeGroup] {
        (value.array ?? []).compactMap { item in
            guard let group = item.object else { return nil }
            let sections: [LookinAttributeSection] = (group["attrSections"]?.array ?? []).compactMap { item in
                guard let section = item.object else { return nil }
                let attributes: [LookinAttribute] = (section["attributes"]?.array ?? []).compactMap { item in
                    guard let attribute = item.object, let identifier = attribute["identifier"]?.string else {
                        return nil
                    }
                    let type = LookinAttributeType(rawValue: Int(attribute["attrType"]?.int64 ?? 0))
                    let extra = attribute["extraValue"].flatMap { $0.isNull ? nil : Self.value($0) }
                    return LookinAttribute(
                        identifier: identifier, title: attribute["displayTitle"]?.string, type: type,
                        value: attributeValue(attribute["value"] ?? .null, type: type), extraValue: extra)
                }
                return LookinAttributeSection(identifier: section["identifier"]?.string ?? "", attributes: attributes)
            }
            return LookinAttributeGroup(
                identifier: group["identifier"]?.string ?? "", title: group["userCustomTitle"]?.string,
                sections: sections)
        }
    }

    /// `LookinDisplayItem` and its subitems.
    static func node(_ value: ArchiveValue, depth: Int = 0) -> LookinViewNode? {
        guard depth < 400, let item = value.object else { return nil }
        let view = item["viewObject"]?.object
        let layer = item["layerObject"]?.object
        guard let layerOID = oid(layer?["oid"]) ?? oid(view?["oid"]) else { return nil }
        let chain = (view ?? layer)?["classChainList"]?.array?.compactMap(\.string) ?? []
        let className = chain.first ?? (view == nil ? "CALayer" : "UIView")
        let frame = rect(item["frame"]) ?? .zero
        var ivars: [String] = []
        for object in [view, layer].compactMap({ $0 }) {
            for trace in object["ivarTraces"]?.array ?? [] {
                guard let ivar = trace["ivarName"]?.string else { continue }
                let host = trace["hostClassName"]?.string
                let name = host.map { "\($0).\(ivar)" } ?? ivar
                if !ivars.contains(name) { ivars.append(name) }
            }
        }
        let controller = item["hostViewControllerObject"]?.object
        let controllerRef = controller.flatMap { controller -> LookinObjectReference? in
            guard let oid = oid(controller["oid"]) else { return nil }
            let name = controller["classChainList"]?.array?.first?.string ?? "UIViewController"
            return LookinObjectReference(oid: oid, className: name)
        }
        let trace = view?["specialTrace"]?.string ?? layer?["specialTrace"]?.string
        let customTitle = item["customDisplayTitle"]?.string ?? item["customInfo"]?["title"]?.string
        return LookinViewNode(
            viewOID: view.flatMap { oid($0["oid"]) }, layerOID: layerOID, className: className, classChain: chain,
            frame: frame, bounds: rect(item["bounds"]), isHidden: item["hidden"]?.bool ?? false,
            alpha: item["alpha"]?.double ?? 1, isKeyWindow: item["representedAsKeyWindow"]?.bool ?? false,
            viewController: controllerRef, ivarNames: ivars, specialTrace: trace?.isEmpty == true ? nil : trace,
            customTitle: customTitle?.isEmpty == true ? nil : customTitle,
            backgroundColor: color(item["backgroundColor"]),
            canCaptureImage: item["shouldCaptureImage"]?.bool ?? true,
            children: (item["subitems"]?.array ?? []).compactMap { node($0, depth: depth + 1) })
    }

    /// `LookinAppInfo` into an app record.
    static func apply(appInfo value: ArchiveValue?, to app: inout LookinApp) -> Data? {
        guard let info = value?.object else { return nil }
        app.name = info["5"]?.string ?? app.name
        app.bundleIdentifier = info["appBundleIdentifier"]?.string ?? app.bundleIdentifier
        app.deviceDescription = info["3"]?.string ?? app.deviceDescription
        app.osDescription = info["4"]?.string ?? app.osDescription
        app.serverVersion = info["serverReadableVersion"]?.string ?? app.serverVersion
        if let width = info["6"]?.double, let height = info["7"]?.double, width > 0, height > 0 {
            app.screenSize = CGSize(width: width, height: height)
        }
        if let scale = info["screenScale"]?.double, scale > 0 { app.screenScale = scale }
        return info["2"]?.data
    }
}
