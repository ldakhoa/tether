import Compression
import Foundation

/// Writes a zip archive in memory: deflate where it makes a file smaller, stored otherwise, with
/// UTF-8 names. No dependencies and no processes, so an export never needs anything but this Mac.
enum ZipWriter {
    struct Entry {
        /// Path inside the archive; a trailing `/` makes a folder entry (no data).
        var path: String
        var data: Data
        var modified: Date
    }

    static func archive(_ entries: [Entry]) -> Data {
        var output = Data()
        var central = Data()
        for entry in entries {
            let isFolder = entry.path.hasSuffix("/")
            let name = Data(entry.path.utf8)
            let crc = isFolder ? 0 : crc32(entry.data)
            let compressed = isFolder ? nil : deflate(entry.data)
            let payload = compressed ?? entry.data
            let method: UInt16 = compressed == nil ? 0 : 8
            let (time, date) = dosTimestamp(entry.modified)
            let offset = UInt32(output.count)

            output.appendLE(UInt32(0x0403_4B50))
            output.appendLE(UInt16(20))
            output.appendLE(UInt16(0x0800))
            output.appendLE(method)
            output.appendLE(time)
            output.appendLE(date)
            output.appendLE(crc)
            output.appendLE(UInt32(payload.count))
            output.appendLE(UInt32(isFolder ? 0 : entry.data.count))
            output.appendLE(UInt16(name.count))
            output.appendLE(UInt16(0))
            output.append(name)
            output.append(payload)

            central.appendLE(UInt32(0x0201_4B50))
            central.appendLE(UInt16(0x031E))  // made on Unix, version 3.0
            central.appendLE(UInt16(20))
            central.appendLE(UInt16(0x0800))
            central.appendLE(method)
            central.appendLE(time)
            central.appendLE(date)
            central.appendLE(crc)
            central.appendLE(UInt32(payload.count))
            central.appendLE(UInt32(isFolder ? 0 : entry.data.count))
            central.appendLE(UInt16(name.count))
            central.appendLE(UInt16(0))
            central.appendLE(UInt16(0))
            central.appendLE(UInt16(0))
            central.appendLE(UInt16(0))
            central.appendLE(isFolder ? UInt32(0o040755) << 16 | 0x10 : UInt32(0o100644) << 16)
            central.appendLE(offset)
            central.append(name)
        }
        let centralOffset = UInt32(output.count)
        output.append(central)
        output.appendLE(UInt32(0x0605_4B50))
        output.appendLE(UInt16(0))
        output.appendLE(UInt16(0))
        output.appendLE(UInt16(entries.count))
        output.appendLE(UInt16(entries.count))
        output.appendLE(UInt32(central.count))
        output.appendLE(centralOffset)
        output.appendLE(UInt16(0))
        return output
    }

    /// Raw deflate, or nil when it would not be smaller.
    private static func deflate(_ data: Data) -> Data? {
        guard data.count > 64 else { return nil }
        let capacity = data.count
        var output = Data(count: capacity)
        let written = output.withUnsafeMutableBytes { destination in
            data.withUnsafeBytes { source in
                compression_encode_buffer(
                    destination.bindMemory(to: UInt8.self).baseAddress!, capacity,
                    source.bindMemory(to: UInt8.self).baseAddress!, data.count, nil, COMPRESSION_ZLIB)
            }
        }
        guard written > 0, written < data.count else { return nil }
        output.removeSubrange(written...)
        return output
    }

    private static let crcTable: [UInt32] = (0..<256).map { index in
        var value = UInt32(index)
        for _ in 0..<8 { value = value & 1 == 1 ? 0xEDB8_8320 ^ (value >> 1) : value >> 1 }
        return value
    }

    static func crc32(_ data: Data) -> UInt32 {
        var value: UInt32 = 0xFFFF_FFFF
        for byte in data { value = crcTable[Int((value ^ UInt32(byte)) & 0xFF)] ^ (value >> 8) }
        return value ^ 0xFFFF_FFFF
    }

    private static func dosTimestamp(_ date: Date) -> (UInt16, UInt16) {
        let parts = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute, .second], from: date)
        let year = max(1980, parts.year ?? 1980) - 1980
        let time = UInt16(((parts.hour ?? 0) << 11) | ((parts.minute ?? 0) << 5) | ((parts.second ?? 0) / 2))
        let day = UInt16((year << 9) | ((parts.month ?? 1) << 5) | (parts.day ?? 1))
        return (time, day)
    }
}

extension Data {
    fileprivate mutating func appendLE<Value: FixedWidthInteger>(_ value: Value) {
        var little = value.littleEndian
        Swift.withUnsafeBytes(of: &little) { append(contentsOf: $0) }
    }
}
