import Foundation

/// Writes protocol buffer messages field by field: only the wire types the emulator's control
/// service uses.
struct ProtoWriter {
    private(set) var data = Data()

    mutating func varint(_ field: Int, _ value: UInt64) {
        guard value != 0 else { return }
        key(field, wireType: 0)
        Self.appendVarint(value, to: &data)
    }

    mutating func int(_ field: Int, _ value: Int) {
        // Negative int32 values are sign-extended to ten bytes, as protobuf does.
        varint(field, UInt64(bitPattern: Int64(value)))
    }

    mutating func bool(_ field: Int, _ value: Bool) {
        varint(field, value ? 1 : 0)
    }

    mutating func string(_ field: Int, _ value: String) {
        bytes(field, Data(value.utf8))
    }

    mutating func bytes(_ field: Int, _ value: Data) {
        guard !value.isEmpty else { return }
        key(field, wireType: 2)
        Self.appendVarint(UInt64(value.count), to: &data)
        data.append(value)
    }

    mutating func message(_ field: Int, _ build: (inout ProtoWriter) -> Void) {
        var nested = ProtoWriter()
        build(&nested)
        key(field, wireType: 2)
        Self.appendVarint(UInt64(nested.data.count), to: &data)
        data.append(nested.data)
    }

    mutating func double(_ field: Int, _ value: Double) {
        key(field, wireType: 1)
        data.appendLE(value.bitPattern)
    }

    /// A packed repeated float.
    mutating func floats(_ field: Int, _ values: [Float]) {
        guard !values.isEmpty else { return }
        key(field, wireType: 2)
        Self.appendVarint(UInt64(values.count * 4), to: &data)
        for value in values { data.appendLE(value.bitPattern) }
    }

    private mutating func key(_ field: Int, wireType: UInt64) {
        Self.appendVarint(UInt64(field) << 3 | wireType, to: &data)
    }

    static func appendVarint(_ value: UInt64, to data: inout Data) {
        var value = value
        while value >= 0x80 {
            data.append(UInt8(value & 0x7F) | 0x80)
            value >>= 7
        }
        data.append(UInt8(value))
    }
}

/// Reads the fields of one protocol buffer message.
struct ProtoReader {
    enum Value {
        case varint(UInt64)
        case fixed64(UInt64)
        case bytes(Data)
        case fixed32(UInt32)
    }

    /// Every field in order. Unknown wire types end the message.
    static func fields(_ data: Data) -> [(Int, Value)] {
        var fields: [(Int, Value)] = []
        var index = data.startIndex
        func varint() -> UInt64? {
            var result: UInt64 = 0
            var shift: UInt64 = 0
            while index < data.endIndex {
                let byte = data[index]
                index += 1
                result |= UInt64(byte & 0x7F) << shift
                if byte & 0x80 == 0 { return result }
                shift += 7
                if shift > 63 { return nil }
            }
            return nil
        }
        while index < data.endIndex {
            guard let key = varint() else { break }
            let field = Int(key >> 3)
            switch key & 7 {
            case 0:
                guard let value = varint() else { return fields }
                fields.append((field, .varint(value)))
            case 1:
                guard data.endIndex - index >= 8 else { return fields }
                fields.append((field, .fixed64(data[index..<index + 8].readLE(UInt64.self, at: 0))))
                index += 8
            case 2:
                guard let length = varint(), length <= UInt64(data.endIndex - index) else { return fields }
                // Zero-copy slice: avoids copying multi-megabyte image payloads on every scan.
                fields.append((field, .bytes(data[index..<index + Int(length)])))
                index += Int(length)
            case 5:
                guard data.endIndex - index >= 4 else { return fields }
                fields.append((field, .fixed32(data[index..<index + 4].readLE(UInt32.self, at: 0))))
                index += 4
            default:
                return fields
            }
        }
        return fields
    }

    static func varint(_ data: Data, field: Int) -> UInt64? {
        for (number, value) in fields(data) where number == field {
            if case .varint(let value) = value { return value }
        }
        return nil
    }

    static func bytes(_ data: Data, field: Int) -> Data? {
        for (number, value) in fields(data) where number == field {
            if case .bytes(let value) = value { return value }
        }
        return nil
    }

    static func double(_ data: Data, field: Int) -> Double? {
        for (number, value) in fields(data) where number == field {
            if case .fixed64(let bits) = value { return Double(bitPattern: bits) }
        }
        return nil
    }

    static func string(_ data: Data, field: Int) -> String? {
        bytes(data, field: field).map { String(decoding: $0, as: UTF8.self) }
    }

    /// Reads a repeated float field, supporting both packed (wire type 2) and unpacked (wire type 5).
    static func floats(_ data: Data, field: Int) -> [Float] {
        var result: [Float] = []
        for (number, value) in fields(data) where number == field {
            switch value {
            case .fixed32(let bits):
                result.append(Float(bitPattern: bits))
            case .bytes(let packed):
                var offset = 0
                while offset + 4 <= packed.count {
                    result.append(Float(bitPattern: packed.readLE(UInt32.self, at: offset)))
                    offset += 4
                }
            default:
                break
            }
        }
        return result
    }
}
