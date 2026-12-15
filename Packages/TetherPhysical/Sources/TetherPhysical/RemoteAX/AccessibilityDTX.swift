import Foundation
import TetherCore
import TetherPhysicalBridge

/// The accessibility daemon uses DTX on its tunnel port, with calls on the control channel.
/// The header and payload are little-endian. Only uncompressed calls with one archived argument
/// and empty acknowledgements are needed here.
struct AccessibilityDTX {
    static let capabilities = "_notifyOfPublishedCapabilities:"
    static let subscribe = "clientNeedsAccessibility:"
    static let push = "processDataFromRemoteDevice:"
    static let invalid = DeviceError.operationFailed("The device sent an invalid accessibility message.")
    private static let magic: UInt32 = 0x1F3D5B79
    private static let maxSize = 16 * 1024 * 1024

    let selector: String?
    let argument: Data
    let reply: Data?

    /// Message header, then payload header. Fragment index and count occupy a half-word each.
    private static func header(id: UInt32, channel: UInt32, reply: Bool, auxiliary: Int, object: Int) -> Data {
        let size = UInt32(auxiliary + object)
        return Data(words: [
            magic, 32, 1 << 16, 16 + size, id, reply ? 1 : 0, channel, 0,
            reply ? 0 : 2, UInt32(auxiliary), size, 0,
        ])
    }

    static func call(_ selector: String, _ value: NSObject, id: UInt32) throws -> Data {
        let method = try NSKeyedArchiver.archivedData(withRootObject: selector, requiringSecureCoding: true)
        let parameter = try NSKeyedArchiver.archivedData(withRootObject: value, requiringSecureCoding: true)
        let size = UInt32(parameter.count)
        var packet = header(id: id, channel: 0, reply: false, auxiliary: parameter.count + 28, object: method.count)
        // An auxiliary dictionary with an anonymous key (10) and an archived object (2).
        packet.append(Data(words: [0x1F0, 0, size + 12, 0, 10, 2, size]))
        packet.append(parameter)
        packet.append(method)
        return packet
    }

    static func read(from channel: any AccessibilityChannel) async throws -> Self {
        let first = try await channel.receive(32)
        guard first.count == 32, first.word(0) == magic, first.word(1) == 32, first.word(7) <= 1 else { throw invalid }
        let fragments = first.word(2) >> 16
        let size = Int(first.word(3))
        guard first.word(2) & 0xffff == 0, (1...1024).contains(fragments), (16...maxSize).contains(size) else {
            throw invalid
        }

        var body = Data(capacity: size)
        if fragments == 1 {
            body = try await channel.receive(size)
        } else {
            // The first header declares the total and is immediately followed by fragment 1.
            for index in 1..<fragments {
                let next = try await channel.receive(32)
                guard next.count == 32, next.prefix(8) == first.prefix(8), next.suffix(16) == first.suffix(16),
                      next.word(2) == first.word(2) + index else { throw invalid }
                let length = Int(next.word(3))
                guard length > 0, length <= size - body.count else { throw invalid }
                let part = try await channel.receive(length)
                guard part.count == length else { throw invalid }
                body.append(part)
            }
        }

        guard body.count == size, body.word(2) == size - 16, body.word(3) == 0 else { throw invalid }
        let reply = first.word(7) == 1 && first.word(5) == 0
            ? header(id: first.word(4), channel: first.word(6), reply: true, auxiliary: 0, object: 0) : nil
        if body.word(0) == 0, size == 16, body.word(1) == 0 {
            return Self(selector: nil, argument: Data(), reply: reply)
        }
        let auxiliary = Int(body.word(1))
        let method = size - 16 - auxiliary
        guard body.word(0) == 2, (1...4096).contains(method),
              let name = TPBAXUnarchive(Data(body.suffix(method)), NSString.self) as? String else { throw invalid }
        guard first.word(5) == 0, first.word(6) == 0 else {
            return Self(selector: nil, argument: Data(), reply: reply)
        }
        var argument = Data()
        if name == push {
            guard auxiliary > 28, body.word(4) & 0xff == 0xf0, body.word(6) == auxiliary - 16,
                  body.word(7) == 0, body.word(8) == 10, body.word(9) == 2, body.word(10) == auxiliary - 28,
                  let data = TPBAXUnarchive(Data(body.dropFirst(44).prefix(auxiliary - 28)), NSData.self) as? Data,
                  !data.isEmpty else { throw invalid }
            argument = data
        }
        return Self(selector: name, argument: argument, reply: reply)
    }
}

private extension Data {
    init(words: [UInt32]) {
        self = words.map(\.littleEndian).withUnsafeBytes { Data($0) }
    }

    /// The enclosing header's size is checked before reading its fields.
    func word(_ index: Int) -> UInt32 {
        withUnsafeBytes { UInt32(littleEndian: $0.loadUnaligned(fromByteOffset: index * 4, as: UInt32.self)) }
    }
}
