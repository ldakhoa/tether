import Foundation
import TetherCore
import UniformTypeIdentifiers

/// Text for sizes, durations and bodies in the Network tab.
public enum NetworkFormat {
    /// "0 B", "512 B", "4.2 KB", "1.3 MB".
    public static func byteCount(_ bytes: Int64) -> String {
        if bytes < 1_000 { return "\(max(0, bytes)) B" }
        return bytes.formatted(.byteCount(style: .file, spellsOutZero: false))
    }

    /// "85 ms", "1.24 s", "12.5 s", "2 min 5 s".
    public static func duration(_ interval: TimeInterval) -> String {
        let seconds = max(0, interval)
        if seconds < 1 { return "\(Int((seconds * 1_000).rounded())) ms" }
        if seconds < 10 { return String(format: "%.2f s", seconds) }
        if seconds < 60 { return String(format: "%.1f s", seconds) }
        let whole = Int(seconds.rounded())
        return "\(whole / 60) min \(whole % 60) s"
    }

    /// The media type of a Content-Type value without parameters, lowercased.
    public static func mediaType(_ contentType: String?) -> String? {
        guard let first = contentType?.split(separator: ";", maxSplits: 1).first else { return nil }
        let type = first.trimmingCharacters(in: .whitespaces).lowercased()
        return type.isEmpty ? nil : type
    }

    public static func isJSON(_ mediaType: String) -> Bool {
        mediaType == "application/json" || mediaType.hasSuffix("+json") || mediaType == "text/json"
    }

    public static func isImage(_ mediaType: String) -> Bool {
        mediaType.hasPrefix("image/")
    }

    public static func isText(_ mediaType: String) -> Bool {
        if mediaType.hasPrefix("text/") || isJSON(mediaType) || mediaType.hasSuffix("+xml") { return true }
        return [
            "application/xml", "application/javascript", "application/x-javascript", "application/ecmascript",
            "application/x-www-form-urlencoded", "application/graphql", "application/x-ndjson", "application/yaml",
        ].contains(mediaType)
    }

    /// "json" for "application/json"; nil when unknown.
    public static func fileExtension(forMediaType mediaType: String) -> String? {
        if isJSON(mediaType) { return "json" }
        return UTType(mimeType: mediaType)?.preferredFilenameExtension
    }

    /// JSON indented with sorted keys, or nil when `data` is not JSON.
    public static func prettyJSON(_ data: Data) -> String? {
        guard let object = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]),
            let pretty = try? JSONSerialization.data(
                withJSONObject: object,
                options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes, .fragmentsAllowed]
            )
        else { return nil }
        return String(decoding: pretty, as: UTF8.self)
    }

    /// How a body should be shown, from its content type (or the request's, when the body has
    /// none) and its bytes.
    public static func content(of body: NetworkBody, fallbackContentType: String? = nil) -> NetworkModel.BodyContent {
        let type = mediaType(body.contentType ?? fallbackContentType) ?? "application/octet-stream"
        if isJSON(type), let pretty = prettyJSON(body.data) { return .json(pretty) }
        if isImage(type) { return .image(body.data) }
        if isText(type) || type == "application/octet-stream" && looksLikeText(body.data),
            let text = String(data: body.data, encoding: .utf8)
        {
            return .text(text)
        }
        return .binary(body.data.count, type)
    }

    /// True for data that decodes as UTF-8 without control characters other than whitespace:
    /// an untyped body that is really text.
    static func looksLikeText(_ data: Data) -> Bool {
        guard !data.isEmpty, let text = String(data: data, encoding: .utf8) else { return false }
        return !text.unicodeScalars.prefix(4_096).contains {
            $0.value < 0x20 && $0 != "\n" && $0 != "\r" && $0 != "\t"
        }
    }
}
