import Foundation

/// A value from a binary property list, including the `UID` type keyed archives use for object
/// references (which `PropertyListSerialization` only hands out as an opaque private class).
enum PlistValue: Equatable, Sendable {
    case null
    case bool(Bool)
    case integer(Int64)
    case real(Double)
    case date(Double)
    case data(Data)
    case string(String)
    case uid(Int)
    case array([PlistValue])
    case dictionary([String: PlistValue])

    subscript(key: String) -> PlistValue? {
        if case .dictionary(let entries) = self { entries[key] } else { nil }
    }
}

/// Reads `bplist00` data. Written from Apple's published description of the format
/// (CFBinaryPList.c's header comment); objects are decoded on demand with a depth limit, so
/// hostile input fails with an error instead of recursing forever.
struct BinaryPlistReader {
    struct Malformed: Error, CustomStringConvertible {
        var description: String
    }

    private let bytes: [UInt8]
    private let offsetSize: Int
    private let referenceSize: Int
    private let offsets: [Int]
    private let top: Int

    static func read(_ data: Data) throws -> PlistValue {
        let reader = try BinaryPlistReader(data)
        return try reader.object(at: reader.top, depth: 0)
    }

    private init(_ data: Data) throws {
        bytes = [UInt8](data)
        guard bytes.count >= 40, bytes.starts(with: Array("bplist0".utf8)) else {
            throw Malformed(description: "not a binary property list")
        }
        let trailer = bytes.count - 32
        offsetSize = Int(bytes[trailer + 6])
        referenceSize = Int(bytes[trailer + 7])
        guard (1...8).contains(offsetSize), (1...8).contains(referenceSize) else {
            throw Malformed(description: "bad trailer")
        }
        let count = try Self.unsigned(bytes, at: trailer + 8, size: 8)
        top = try Self.unsigned(bytes, at: trailer + 16, size: 8)
        let tableStart = try Self.unsigned(bytes, at: trailer + 24, size: 8)
        guard count > 0, count < bytes.count, top < count,
            tableStart >= 8, tableStart + count * offsetSize <= trailer
        else { throw Malformed(description: "bad trailer") }
        var offsets: [Int] = []
        offsets.reserveCapacity(count)
        for index in 0..<count {
            let offset = try Self.unsigned(bytes, at: tableStart + index * offsetSize, size: offsetSize)
            guard offset >= 8, offset < tableStart else { throw Malformed(description: "bad offset") }
            offsets.append(offset)
        }
        self.offsets = offsets
    }

    private static func unsigned(_ bytes: [UInt8], at position: Int, size: Int) throws -> Int {
        guard position >= 0, position + size <= bytes.count, size <= 8 else {
            throw Malformed(description: "read past the end")
        }
        var value: UInt64 = 0
        for index in 0..<size { value = value << 8 | UInt64(bytes[position + index]) }
        guard value <= UInt64(Int.max) else { throw Malformed(description: "number too large") }
        return Int(value)
    }

    private func object(at index: Int, depth: Int) throws -> PlistValue {
        guard depth < 512 else { throw Malformed(description: "nested too deeply") }
        guard offsets.indices.contains(index) else { throw Malformed(description: "bad object reference") }
        let start = offsets[index]
        let marker = bytes[start]
        let high = marker >> 4
        let low = Int(marker & 0x0F)
        switch high {
        case 0x0:
            switch marker {
            case 0x00: return .null
            case 0x08: return .bool(false)
            case 0x09: return .bool(true)
            default: throw Malformed(description: "unknown marker \(marker)")
            }
        case 0x1:
            let size = 1 << low
            if size == 16 {
                // 128-bit integers only hold 64-bit values in practice; keep the low half.
                return .integer(Int64(bitPattern: UInt64(try Self.unsigned(bytes, at: start + 9, size: 8))))
            }
            guard size <= 8, start + 1 + size <= bytes.count else { throw Malformed(description: "bad integer") }
            var value: UInt64 = 0
            for offset in 0..<size { value = value << 8 | UInt64(bytes[start + 1 + offset]) }
            // 1, 2 and 4 byte integers are unsigned; 8 byte ones are signed.
            return .integer(size == 8 ? Int64(bitPattern: value) : Int64(value))
        case 0x2:
            let size = 1 << low
            guard start + 1 + size <= bytes.count else { throw Malformed(description: "bad real") }
            let raw = UInt64(try Self.unsigned(bytes, at: start + 1, size: size, allowingFullWidth: true))
            switch size {
            case 4: return .real(Double(Float(bitPattern: UInt32(truncatingIfNeeded: raw))))
            case 8: return .real(Double(bitPattern: raw))
            default: throw Malformed(description: "bad real size")
            }
        case 0x3:
            guard marker == 0x33 else { throw Malformed(description: "bad date") }
            let raw = UInt64(try Self.unsigned(bytes, at: start + 1, size: 8, allowingFullWidth: true))
            return .date(Double(bitPattern: raw))
        case 0x4:
            let (count, body) = try length(low, at: start)
            guard body + count <= bytes.count else { throw Malformed(description: "data past the end") }
            return .data(Data(bytes[body..<(body + count)]))
        case 0x5:
            let (count, body) = try length(low, at: start)
            guard body + count <= bytes.count else { throw Malformed(description: "string past the end") }
            return .string(String(decoding: bytes[body..<(body + count)], as: UTF8.self))
        case 0x6:
            let (count, body) = try length(low, at: start)
            guard body + count * 2 <= bytes.count else { throw Malformed(description: "string past the end") }
            var units: [UInt16] = []
            units.reserveCapacity(count)
            for offset in 0..<count {
                units.append(UInt16(bytes[body + offset * 2]) << 8 | UInt16(bytes[body + offset * 2 + 1]))
            }
            return .string(String(decoding: units, as: UTF16.self))
        case 0x8:
            return .uid(try Self.unsigned(bytes, at: start + 1, size: low + 1))
        case 0xA, 0xC:
            let (count, body) = try length(low, at: start)
            var items: [PlistValue] = []
            items.reserveCapacity(min(count, 4096))
            for offset in 0..<count {
                let reference = try Self.unsigned(bytes, at: body + offset * referenceSize, size: referenceSize)
                items.append(try object(at: reference, depth: depth + 1))
            }
            return .array(items)
        case 0xD:
            let (count, body) = try length(low, at: start)
            var entries: [String: PlistValue] = [:]
            for offset in 0..<count {
                let keyReference = try Self.unsigned(bytes, at: body + offset * referenceSize, size: referenceSize)
                let valueReference = try Self.unsigned(
                    bytes, at: body + (count + offset) * referenceSize, size: referenceSize)
                guard case .string(let key) = try object(at: keyReference, depth: depth + 1) else {
                    throw Malformed(description: "dictionary key is not a string")
                }
                entries[key] = try object(at: valueReference, depth: depth + 1)
            }
            return .dictionary(entries)
        default:
            throw Malformed(description: "unknown marker \(marker)")
        }
    }

    private static func unsigned(_ bytes: [UInt8], at position: Int, size: Int, allowingFullWidth: Bool) throws -> UInt64 {
        guard position >= 0, position + size <= bytes.count, size <= 8 else {
            throw Malformed(description: "read past the end")
        }
        var value: UInt64 = 0
        for index in 0..<size { value = value << 8 | UInt64(bytes[position + index]) }
        return value
    }

    /// The element count of a data, string, array or dictionary marker, and where its body starts.
    private func length(_ low: Int, at start: Int) throws -> (count: Int, body: Int) {
        if low < 0x0F { return (low, start + 1) }
        guard start + 1 < bytes.count, bytes[start + 1] >> 4 == 0x1 else {
            throw Malformed(description: "bad length")
        }
        let size = 1 << Int(bytes[start + 1] & 0x0F)
        let count = try Self.unsigned(bytes, at: start + 2, size: size)
        guard count < bytes.count * 2 + 1 else { throw Malformed(description: "length too large") }
        return (count, start + 2 + size)
    }
}
