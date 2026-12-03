import Foundation

/// One value of a decoded keyed archive: Foundation collections and scalars become cases of
/// their own, every other class an `.object` with its encoded fields.
indirect enum ArchiveValue: Equatable, Sendable {
    case null
    case bool(Bool)
    case integer(Int64)
    case real(Double)
    case string(String)
    case data(Data)
    case date(Double)
    case array([ArchiveValue])
    case dictionary([String: ArchiveValue])
    case object(ArchivedObject)

    subscript(key: String) -> ArchiveValue? {
        switch self {
        case .object(let object): object.fields[key]
        case .dictionary(let entries): entries[key]
        default: nil
        }
    }

    var string: String? { if case .string(let value) = self { value } else { nil } }
    var data: Data? { if case .data(let value) = self { value } else { nil } }
    var array: [ArchiveValue]? { if case .array(let value) = self { value } else { nil } }
    var object: ArchivedObject? { if case .object(let value) = self { value } else { nil } }

    var int64: Int64? {
        switch self {
        case .integer(let value): value
        case .real(let value) where value.rounded() == value && abs(value) < 9e18: Int64(value)
        case .bool(let value): value ? 1 : 0
        default: nil
        }
    }

    var double: Double? {
        switch self {
        case .integer(let value): Double(value)
        case .real(let value): value
        case .bool(let value): value ? 1 : 0
        default: nil
        }
    }

    var bool: Bool? {
        switch self {
        case .bool(let value): value
        case .integer(let value): value != 0
        case .real(let value): value != 0
        default: nil
        }
    }

    var isNull: Bool { self == .null }
}

struct ArchivedObject: Equatable, Sendable {
    /// The archived class, e.g. `LookinDisplayItem`.
    var className: String
    /// The class and its superclasses as the archive lists them.
    var classChain: [String]
    var fields: [String: ArchiveValue]

    subscript(key: String) -> ArchiveValue? { fields[key] }
}

/// Decodes `NSKeyedArchiver` output without instantiating any class: references are followed
/// by hand, so unknown classes are fine and nothing in the payload can run code here.
enum KeyedArchiveReader {
    struct Malformed: Error, CustomStringConvertible {
        var description: String
    }

    static func decode(_ data: Data) throws -> ArchiveValue {
        let plist: PlistValue
        do {
            plist = try BinaryPlistReader.read(data)
        } catch let error as BinaryPlistReader.Malformed {
            throw Malformed(description: error.description)
        }
        guard case .array(let objects)? = plist["$objects"],
            case .dictionary(let top)? = plist["$top"]
        else { throw Malformed(description: "not a keyed archive") }
        guard let root = top["root"] ?? top.values.first else {
            throw Malformed(description: "the archive has no root")
        }
        var resolver = Resolver(objects: objects)
        return try resolver.resolve(root, depth: 0)
    }

    private struct Resolver {
        let objects: [PlistValue]
        var cache: [Int: ArchiveValue] = [:]
        var inProgress: Set<Int> = []

        init(objects: [PlistValue]) {
            self.objects = objects
        }

        mutating func resolve(_ value: PlistValue, depth: Int) throws -> ArchiveValue {
            guard depth < 256 else { throw Malformed(description: "nested too deeply") }
            switch value {
            case .uid(let index): return try reference(index, depth: depth)
            case .null: return .null
            case .bool(let flag): return .bool(flag)
            case .integer(let number): return .integer(number)
            case .real(let number): return .real(number)
            case .date(let time): return .date(time)
            case .data(let bytes): return .data(bytes)
            case .string(let text): return text == "$null" ? .null : .string(text)
            case .array(let items): return .array(try items.map { try resolve($0, depth: depth + 1) })
            case .dictionary(let entries):
                var result: [String: ArchiveValue] = [:]
                for (key, item) in entries { result[key] = try resolve(item, depth: depth + 1) }
                return .dictionary(result)
            }
        }

        private mutating func reference(_ index: Int, depth: Int) throws -> ArchiveValue {
            guard objects.indices.contains(index) else { throw Malformed(description: "bad reference \(index)") }
            if let cached = cache[index] { return cached }
            // A reference back to an object being decoded (a parent pointer): leave it out.
            guard !inProgress.contains(index) else { return .null }
            inProgress.insert(index)
            defer { inProgress.remove(index) }
            let resolved = try decodeObject(objects[index], depth: depth)
            cache[index] = resolved
            return resolved
        }

        private mutating func decodeObject(_ value: PlistValue, depth: Int) throws -> ArchiveValue {
            guard case .dictionary(let fields) = value, case .uid(let classIndex)? = fields["$class"] else {
                return try resolve(value, depth: depth + 1)
            }
            guard objects.indices.contains(classIndex),
                case .string(let className)? = objects[classIndex]["$classname"]
            else { throw Malformed(description: "object without a class name") }
            var chain: [String] = []
            if case .array(let classes)? = objects[classIndex]["$classes"] {
                chain = classes.compactMap { if case .string(let name) = $0 { name } else { nil } }
            }
            let isA = { (name: String) in chain.contains(name) || className == name }
            func field(_ key: String) throws -> ArchiveValue? {
                guard let raw = fields[key] else { return nil }
                return try resolve(raw, depth: depth + 1)
            }
            if isA("NSDictionary") {
                guard case .array(let keys)? = fields["NS.keys"], case .array(let values)? = fields["NS.objects"],
                    keys.count == values.count
                else { return .dictionary([:]) }
                var result: [String: ArchiveValue] = [:]
                for (key, item) in zip(keys, values) {
                    let resolvedKey = try resolve(key, depth: depth + 1)
                    let name: String
                    switch resolvedKey {
                    case .string(let text): name = text
                    case .integer(let number): name = String(number)
                    default: continue
                    }
                    result[name] = try resolve(item, depth: depth + 1)
                }
                return .dictionary(result)
            }
            if isA("NSArray") || isA("NSSet") || isA("NSOrderedSet") {
                guard case .array(let items)? = fields["NS.objects"] else { return .array([]) }
                return .array(try items.map { try resolve($0, depth: depth + 1) })
            }
            if isA("NSString") {
                if let text = try field("NS.string")?.string { return .string(text) }
                if case .data(let bytes)? = fields["NS.bytes"] { return .string(String(decoding: bytes, as: UTF8.self)) }
                return .string("")
            }
            if isA("NSData") {
                if case .data(let bytes)? = fields["NS.data"] ?? fields["NS.bytes"] { return .data(bytes) }
                return .data(Data())
            }
            if isA("NSDate"), case .real(let time)? = fields["NS.time"] {
                return .date(time)
            }
            if isA("NSNull") { return .null }
            var decoded: [String: ArchiveValue] = [:]
            for (key, raw) in fields where key != "$class" {
                decoded[key] = try resolve(raw, depth: depth + 1)
            }
            return .object(ArchivedObject(className: className, classChain: chain, fields: decoded))
        }
    }
}

// MARK: Writing

/// A field of a request object. Integers and flags use the coder's scalar methods, as the
/// receiving side decodes them with `decodeInteger(forKey:)` and `decodeBool(forKey:)`.
enum RequestField {
    case integer(Int)
    case bool(Bool)
    case object(Any?)
}

/// Request objects are archived under LookinServer's class names so its unarchiver builds its
/// own classes from them. One Swift class per archived name, because `NSKeyedArchiver` maps
/// names per class.
class RequestObject: NSObject, NSCoding {
    let fields: [(String, RequestField)]

    init(_ fields: [(String, RequestField)]) {
        self.fields = fields
    }

    required init?(coder: NSCoder) {
        return nil
    }

    func encode(with coder: NSCoder) {
        for (key, field) in fields {
            switch field {
            case .integer(let value): coder.encode(value, forKey: key)
            case .bool(let value): coder.encode(value, forKey: key)
            case .object(let value): coder.encode(value, forKey: key)
            }
        }
    }
}

final class ConnectionAttachmentObject: RequestObject {}
final class AttributeModificationObject: RequestObject {}
final class UpdateTaskObject: RequestObject {}

enum KeyedArchiveWriter {
    static func archive(_ root: Any) throws -> Data {
        let archiver = NSKeyedArchiver(requiringSecureCoding: false)
        archiver.setClassName("LookinConnectionAttachment", for: ConnectionAttachmentObject.self)
        archiver.setClassName("LookinAttributeModification", for: AttributeModificationObject.self)
        archiver.setClassName("LookinStaticAsyncUpdateTask", for: UpdateTaskObject.self)
        archiver.encode(root, forKey: NSKeyedArchiveRootObjectKey)
        archiver.finishEncoding()
        if let error = archiver.error { throw error }
        return archiver.encodedData
    }
}
