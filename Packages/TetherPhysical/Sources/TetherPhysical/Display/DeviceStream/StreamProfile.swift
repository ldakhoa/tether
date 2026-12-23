import Foundation

/// The two video profiles a device's CoreDevice display stream can be asked for.
///
/// The names follow what each is for: `remoteDesktop` is the sharp one (HEVC 4:4:4, 20-60 Mbit/s,
/// the picture split into four horizontal strips), `standard` the light one (HEVC 4:2:0,
/// 0.33-6 Mbit/s, one picture per frame, and a coded size that may shrink when the link is poor).
public enum DeviceStreamProfile: String, Sendable, CaseIterable, Codable {
    case remoteDesktop = "remote-desktop"
    case standard

    /// The stream negotiator mode that asks for this profile.
    var negotiatorMode: Int {
        switch self {
        case .remoteDesktop: 7
        case .standard: 5
        }
    }

    /// The profile a negotiated mode describes.
    init?(negotiatorMode: Int) {
        switch negotiatorMode {
        case 7: self = .remoteDesktop
        case 5: self = .standard
        default: return nil
        }
    }

    /// Strips per frame when the answer does not say.
    var defaultTiles: Int {
        switch self {
        case .remoteDesktop: 4
        case .standard: 1
        }
    }

    /// The feature list the sender uses when the answer does not carry one.
    var defaultFeatures: StreamFeatureList {
        switch self {
        case .remoteDesktop: StreamFeatureList("XR:16/9,5/8;LF:-1;POSE:4;AR:16/9,5/8;HTS:2;SW:0;FLS;POS:5;EOD:1;RR:3")
        case .standard: StreamFeatureList("VRAE:0;SW:1;FLS")
        }
    }

    /// How the profile is named to the person looking at the mirror.
    public var displayName: String {
        switch self {
        case .remoteDesktop: "HEVC 4:4:4"
        case .standard: "HEVC 4:2:0"
        }
    }
}

/// The codec feature list string a stream negotiates (for example `VRAE:0;SW:1;FLS`).
///
/// A feature with a whole number in 0...6 after its name occupies that bit of the control byte the
/// sender appends to the last NAL unit of each picture; its payload, if it has one, sits in front
/// of the control byte. Other entries (`XR:16/9,5/8`, `LF:-1`, a bare `FLS`) describe the stream
/// and take no room in the trailer.
public struct StreamFeatureList: Equatable, Sendable, CustomStringConvertible {
    /// Feature names by control-byte bit.
    let bits: [Int: String]
    /// Whether pictures end with a control trailer at all (the `FLS` entry).
    let hasTrailer: Bool
    public let description: String

    /// Payload size in bytes of each trailer feature this receiver knows. A set bit for a feature
    /// that is not listed here makes the trailer unreadable, and the picture is passed on whole.
    static let payloadSizes: [String: Int] = [
        "VRAE": 4, // coded width and height, 16 bits each, big-endian
        "SW": 8, "HTS": 8, "RR": 4, "POSE": 6, "POS": 3,
        "EOD": 0, // flag only: the last strip of a frame
    ]

    public init(_ text: String) {
        description = text
        var bits: [Int: String] = [:]
        var hasTrailer = false
        for entry in text.split(separator: ";") {
            let parts = entry.split(separator: ":", maxSplits: 1).map { String($0) }
            guard let name = parts.first, !name.isEmpty else { continue }
            if name == "FLS" { hasTrailer = true }
            if parts.count == 2, let bit = Int(parts[1]), (0...6).contains(bit) { bits[bit] = name }
        }
        self.bits = bits
        self.hasTrailer = hasTrailer
    }

    func bit(of feature: String) -> Int? {
        bits.first { $0.value == feature }?.key
    }
}

/// What the control trailer at the end of a picture said.
struct ControlTrailer: Equatable, Sendable {
    /// The control byte: one bit per feature present.
    let control: UInt8
    /// Payloads by feature name, unescaped.
    let payloads: [String: Data]
    /// How many bytes of the escaped NAL unit the trailer takes, counted from its end.
    let length: Int

    /// The coded size the sender used for this picture, from a `VRAE` payload.
    var resolution: PanelResolution? {
        guard let payload = payloads["VRAE"], payload.count == 4 else { return nil }
        let bytes = [UInt8](payload)
        let width = Int(bytes[0]) << 8 | Int(bytes[1])
        let height = Int(bytes[2]) << 8 | Int(bytes[3])
        guard width > 0, height > 0, width.isMultiple(of: 2), height.isMultiple(of: 2) else { return nil }
        return PanelResolution(width: width, height: height)
    }

    /// Whether the sender marked this picture as the last strip of its frame.
    func endsFrame(in features: StreamFeatureList) -> Bool {
        guard let bit = features.bit(of: "EOD") else { return false }
        return control & (1 << bit) != 0
    }

    /// Reads the trailer at the end of `unit`, a NAL unit as it travels (with emulation
    /// prevention bytes). Returns nil when the trailer does not fit what `features` describes.
    static func parse(_ unit: Data, features: StreamFeatureList) -> ControlTrailer? {
        guard features.hasTrailer else { return nil }
        return unit.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) -> ControlTrailer? in
            // Two bytes of NAL header, at least one byte of slice data, then the control byte.
            guard bytes.count >= 4 else { return nil }
            let control = bytes[bytes.count - 1]
            guard control & 0x80 == 0 else { return nil }
            var names: [String] = []
            var size = 0
            for bit in 0..<7 where control & (1 << bit) != 0 {
                guard let name = features.bits[bit], let payload = StreamFeatureList.payloadSizes[name] else { return nil }
                names.append(name)
                size += payload
            }
            // Walk back from the control byte, dropping emulation prevention bytes (a 3 that
            // follows two zeros and comes before a byte of 3 or less), until the payloads are read.
            var raw: [UInt8] = []
            raw.reserveCapacity(size)
            var index = bytes.count - 2
            while raw.count < size {
                guard index >= 3 else { return nil }
                if isEmulationPrevention(bytes, at: index) {
                    index -= 1
                    continue
                }
                raw.append(bytes[index])
                index -= 1
            }
            // The byte before the first payload byte may be an emulation prevention byte that
            // belongs to the trailer.
            var start = index + 1
            if start >= 3, isEmulationPrevention(bytes, at: start - 1) { start -= 1 }
            guard start >= 3 else { return nil }
            raw.reverse()
            var payloads: [String: Data] = [:]
            var offset = 0
            for name in names {
                let count = StreamFeatureList.payloadSizes[name] ?? 0
                payloads[name] = Data(raw[offset..<(offset + count)])
                offset += count
            }
            let trailer = ControlTrailer(control: control, payloads: payloads, length: bytes.count - start)
            if names.contains("VRAE"), trailer.resolution == nil { return nil }
            return trailer
        }
    }

    private static func isEmulationPrevention(_ bytes: UnsafeRawBufferPointer, at index: Int) -> Bool {
        guard index >= 2, bytes[index] == 3, bytes[index - 1] == 0, bytes[index - 2] == 0 else { return false }
        return index + 1 >= bytes.count || bytes[index + 1] <= 3
    }
}
