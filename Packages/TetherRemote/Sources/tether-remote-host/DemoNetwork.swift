import CoreGraphics
import Foundation
import ImageIO
import Synchronization
import TetherRemoteHost
import UniformTypeIdentifiers

/// Canned network capture for the demo host: once started, a device "makes" a request every
/// second or so from a fixed set (JSON, an image, a large body, client and server errors, a
/// failed connection, an encrypted tunnel), each taking a moment to finish. The replies use the
/// same JSON as the core's `network_*` tools with `"format": "json"`, so the page's Network tab
/// can be tried without a Mac app.
final class DemoNetwork: Sendable {
    static let tools = [
        RemoteTool(name: "network_status", title: "Check network capture"),
        RemoteTool(name: "network_requests", title: "List network requests"),
        RemoteTool(name: "network_request", title: "Read a network request"),
        RemoteTool(name: "network_start", title: "Start network capture"),
        RemoteTool(name: "network_stop", title: "Stop network capture"),
        RemoteTool(name: "network_clear", title: "Clear network requests"),
        RemoteTool(name: "network_set_conditions", title: "Set network conditions"),
    ]

    /// How often a capturing device makes a request.
    static let interval: TimeInterval = 1.2

    private struct Request {
        var id: UInt64
        var template: Int
        var startedAt: Date
        var conditions: String?
    }

    private struct Device {
        var capturing = false
        var startedAt = Date()
        /// Requests made so far since `startedAt`.
        var made = 0
        var requests: [Request] = []
        var conditions: [String: Any]?
    }

    private struct State: @unchecked Sendable {
        var devices: [String: Device] = [:]
        var nextID: UInt64 = 1
    }

    private let state = Mutex(State())

    func call(_ call: RemoteToolCall, arguments: [String: Any]) throws -> RemoteToolOutput {
        let now = Date()
        return state.withLock { state in
            advance(&state, call.deviceID, now)
            var device = state.devices[call.deviceID] ?? Device()
            defer { state.devices[call.deviceID] = device }
            switch call.tool {
            case "network_status":
                return RemoteToolOutput(text: Self.json(status(device)))
            case "network_start":
                if !device.capturing {
                    device.capturing = true
                    device.startedAt = now
                    device.made = 0
                }
                return RemoteToolOutput(text: "Started network capture.")
            case "network_stop":
                device.capturing = false
                return RemoteToolOutput(text: "Stopped network capture.")
            case "network_clear":
                device.requests.removeAll()
                return RemoteToolOutput(text: "Cleared the recorded requests.")
            case "network_set_conditions":
                return setConditions(&device, arguments)
            case "network_requests":
                return RemoteToolOutput(text: Self.json(list(device, arguments, now)))
            case "network_request":
                return detail(device, arguments, now)
            default:
                return RemoteToolOutput(text: "\(call.tool) is not offered by the demo host.", isError: true)
            }
        }
    }

    /// Makes the requests a capturing device has made since the last look.
    private func advance(_ state: inout State, _ deviceID: String, _ now: Date) {
        guard var device = state.devices[deviceID], device.capturing else { return }
        let due = Int(now.timeIntervalSince(device.startedAt) / Self.interval) + 3
        while device.made < due {
            // The first three arrive at once, so the list is not empty for long.
            let offset = max(0, Double(device.made - 2)) * Self.interval
            device.requests.append(Request(
                id: state.nextID, template: device.made % Self.templates.count,
                startedAt: device.startedAt.addingTimeInterval(offset),
                conditions: device.conditions?["label"] as? String
            ))
            state.nextID += 1
            device.made += 1
        }
        // As the core keeps at most 2000 per device.
        if device.requests.count > 2000 { device.requests.removeFirst(device.requests.count - 2000) }
        state.devices[deviceID] = device
    }

    private func status(_ device: Device) -> [String: Any] {
        [
            "capturing": device.capturing,
            "routing": "automatic",
            "android": false,
            "proxyHost": device.capturing ? "127.0.0.1" : NSNull(),
            "proxyPort": device.capturing ? 49152 : NSNull(),
            "certificateUrl": NSNull(),
            "certificateTrust": device.requests.isEmpty ? "unknown" : "trusted",
            "seenTraffic": !device.requests.isEmpty,
            "downloadedCertificate": false,
            "certificateStep": NSNull(),
            "conditions": device.conditions ?? NSNull(),
            "presets": Self.presets.map { ["id": $0.id, "title": $0.title] },
            "recorded": device.requests.count,
            "text": device.capturing
                ? "Network capture is on (demo). Requests appear about once a second."
                : "Network capture is off (demo).",
        ]
    }

    private func setConditions(_ device: inout Device, _ arguments: [String: Any]) -> RemoteToolOutput {
        guard device.capturing else {
            return RemoteToolOutput(text: "Network capture is off. Conditions apply to traffic through Tether's proxy, so start capture first.", isError: true)
        }
        if let id = arguments["preset"] as? String {
            if id == "off" {
                device.conditions = nil
                return RemoteToolOutput(text: "Lifted network conditions.")
            }
            guard let preset = Self.presets.first(where: { $0.id == id }) else {
                return RemoteToolOutput(text: "network_set_conditions: unknown preset \"\(id)\".", isError: true)
            }
            device.conditions = Self.conditions(label: preset.title, latency: preset.latency, down: preset.down, up: preset.up,
                                                failure: preset.failure, offline: preset.offline, hosts: [])
        } else {
            device.conditions = Self.conditions(
                label: "Custom", latency: arguments["latency_ms"] as? Int ?? 0, down: arguments["download_kbps"] as? Int,
                up: arguments["upload_kbps"] as? Int, failure: arguments["failure_percent"] as? Int ?? 0,
                offline: arguments["offline"] as? Bool ?? false, hosts: arguments["hosts"] as? [String] ?? []
            )
        }
        return RemoteToolOutput(text: "Applied network conditions: \(device.conditions?["summary"] as? String ?? "").")
    }

    private func list(_ device: Device, _ arguments: [String: Any], _ now: Date) -> [String: Any] {
        let urlText = (arguments["url_contains"] as? String)?.lowercased()
        let method = (arguments["method"] as? String)?.uppercased()
        let statusText = (arguments["status"] as? String)?.lowercased()
        let afterID = (arguments["after_id"] as? NSNumber)?.uint64Value
        let beforeID = (arguments["before_id"] as? NSNumber)?.uint64Value
        let changedAfter = (arguments["changed_after"] as? String).flatMap { try? Date($0, strategy: .iso8601WithFractions) }
        let limit = min(max(arguments["limit"] as? Int ?? 50, 1), 200)
        let matching = device.requests.filter { request in
            let entry = Self.entry(request, now)
            if let urlText, !(entry["url"] as? String ?? "").lowercased().contains(urlText) { return false }
            if let method, entry["method"] as? String != method { return false }
            if let statusText {
                let status = entry["status"] as? Int
                let failed = entry["state"] as? String == "failed"
                switch statusText {
                case "error": if !(failed || (status ?? 0) >= 400) { return false }
                case let text where text.hasSuffix("xx"): if status.map({ String($0 / 100) }) != String(text.prefix(1)) { return false }
                default: if status.map(String.init) != statusText { return false }
                }
            }
            if let afterID, request.id <= afterID { return false }
            if let beforeID, request.id >= beforeID { return false }
            if let changedAfter {
                let times = Self.times(request)
                let changes = [request.startedAt, times.responded, times.finished].filter { $0 <= now }
                if !changes.contains(where: { $0 > changedAfter }) { return false }
            }
            return true
        }
        return [
            "now": Self.time(now),
            "recorded": device.requests.count,
            "oldestId": device.requests.first.map { $0.id as Any } ?? NSNull(),
            "newestId": device.requests.last.map { $0.id as Any } ?? NSNull(),
            "matching": matching.count,
            "capturing": device.capturing,
            "requests": matching.suffix(limit).map { Self.entry($0, now) },
        ]
    }

    private func detail(_ device: Device, _ arguments: [String: Any], _ now: Date) -> RemoteToolOutput {
        let idText = "\(arguments["id"] ?? "")".trimmingCharacters(in: CharacterSet(charactersIn: "# "))
        guard let id = UInt64(idText), let request = device.requests.first(where: { $0.id == id }) else {
            return RemoteToolOutput(text: "There is no request #\(idText) recorded on this device.", isError: true)
        }
        let template = Self.templates[request.template]
        let maxBytes = min(max(arguments["max_body_bytes"] as? Int ?? 16_384, 1), 262_144)
        let bodies = arguments["body"] as? String ?? "both"
        var entry = Self.entry(request, now)
        entry["requestHeaders"] = Self.headers(template.requestHeaders)
        let finished = (entry["state"] as? String) != "pending"
        entry["responseHeaders"] = finished ? Self.headers(template.responseHeaders) : []
        var images: [RemoteToolImage] = []
        if template.kind != "tunnel" {
            if bodies == "both" || bodies == "request" {
                entry["requestBody"] = Self.body(template.requestBody, type: template.requestType, maxBytes: maxBytes) ?? NSNull()
            }
            if bodies == "both" || bodies == "response" {
                if finished, template.isImage {
                    let png = Self.png
                    entry["responseBody"] = ["size": png.count, "mediaType": "image/png", "captureTruncated": false, "kind": "image",
                                             "shownBytes": 0, "cut": false, "text": NSNull()]
                    entry["responseBodyImage"] = 0
                    images.append(RemoteToolImage(mimeType: "image/png", data: png))
                } else {
                    entry["responseBody"] = finished
                        ? Self.body(template.responseBody, type: template.responseType, maxBytes: maxBytes, truncated: template.captureTruncated) ?? NSNull()
                        : NSNull()
                }
            }
        }
        if arguments["curl"] as? Bool == true {
            entry["curl"] = "curl -X \(template.method) '\(template.url)'"
                + template.requestHeaders.map { " -H '\($0.0): \($0.1)'" }.joined()
                + (template.requestBody.map { " --data-raw '\($0)'" } ?? "")
        }
        return RemoteToolOutput(text: Self.json(entry), images: images)
    }

    // MARK: Canned requests

    private struct Template {
        var kind = "http"
        var method = "GET"
        var url: String
        var status: Int?
        var error: String?
        var requestHeaders: [(String, String)] = [("Accept", "application/json"), ("User-Agent", "NotesDemo/1.2 CFNetwork")]
        var requestBody: String?
        var requestType: String?
        var responseHeaders: [(String, String)] = []
        var responseBody: String?
        var responseType: String?
        var isImage = false
        var captureTruncated = false
        /// Seconds to the response headers and to the end.
        var timing: (Double, Double) = (0.12, 0.2)

        var host: String { URL(string: url)?.host() ?? url }
        var path: String {
            guard let components = URLComponents(string: url) else { return "/" }
            return (components.percentEncodedPath.isEmpty ? "/" : components.percentEncodedPath)
                + (components.percentEncodedQuery.map { "?\($0)" } ?? "")
        }
        var size: Int {
            isImage ? DemoNetwork.png.count : (responseBody?.utf8.count ?? 0)
        }
    }

    private static let notesJSON = #"{"notes":[{"id":1,"title":"Groceries","pinned":true,"updated":"2026-01-31T09:30:00Z"},{"id":2,"title":"Trip ideas","pinned":false,"tags":["travel","later"]},{"id":3,"title":"Meeting notes","pinned":false,"body":null}],"next":null}"#

    private static let largeJSON: String = {
        let items = (1...3000).map { #"{"id":\#($0),"name":"Item \#($0)","price":\#(Double($0) * 1.25),"available":\#($0 % 3 != 0)}"# }
        return #"{"items":["# + items.joined(separator: ",") + "]}"
    }()

    private static let templates: [Template] = [
        Template(url: "https://api.example.com/v1/notes?limit=20", status: 200,
                 responseHeaders: [("Content-Type", "application/json; charset=utf-8"), ("Cache-Control", "no-store"), ("Server", "example")],
                 responseBody: notesJSON, responseType: "application/json", timing: (0.08, 0.11)),
        Template(url: "https://cdn.example.com/avatars/42.png", status: 200,
                 requestHeaders: [("Accept", "image/*"), ("User-Agent", "NotesDemo/1.2 CFNetwork")],
                 responseHeaders: [("Content-Type", "image/png"), ("Cache-Control", "max-age=86400")],
                 responseType: "image/png", isImage: true, timing: (0.05, 0.09)),
        Template(method: "POST", url: "https://api.example.com/v1/notes", status: 201,
                 requestHeaders: [("Content-Type", "application/json"), ("Authorization", "Bearer demo-token"), ("Accept", "application/json")],
                 requestBody: #"{"title":"New note","body":"Written in the demo"}"#, requestType: "application/json",
                 responseHeaders: [("Content-Type", "application/json"), ("Location", "/v1/notes/4")],
                 responseBody: #"{"id":4,"title":"New note","created":"2026-01-31T09:31:00Z"}"#, responseType: "application/json",
                 timing: (0.21, 0.23)),
        Template(url: "https://api.example.com/v1/profile", status: 401,
                 responseHeaders: [("Content-Type", "application/json"), ("WWW-Authenticate", "Bearer")],
                 responseBody: #"{"error":"token expired"}"#, responseType: "application/json", timing: (0.06, 0.07)),
        Template(url: "https://api.example.com/v1/catalog", status: 200,
                 responseHeaders: [("Content-Type", "application/json"), ("Content-Encoding", "gzip")],
                 responseBody: largeJSON, responseType: "application/json", timing: (0.3, 1.4)),
        Template(url: "http://192.0.2.4:8080/health", error: "Could not connect to the server.", timing: (0, 2.0)),
        Template(url: "https://api.example.com/v1/search?q=weekly%20plan&page=2", status: 503,
                 responseHeaders: [("Content-Type", "text/html"), ("Retry-After", "30")],
                 responseBody: "<html><body><h1>Service Unavailable</h1><p>Try again later.</p></body></html>",
                 responseType: "text/html", timing: (0.4, 0.41)),
        Template(kind: "tunnel", method: "CONNECT", url: "pinned.example.net:443", requestHeaders: [], timing: (0, 0.8)),
        Template(url: "https://cdn.example.com/fonts/Inter.woff2", status: 200,
                 requestHeaders: [("Accept", "*/*")], responseHeaders: [("Content-Type", "font/woff2")],
                 responseBody: String(repeating: "\u{1}", count: 2048), responseType: "font/woff2", timing: (0.04, 0.12)),
    ]

    private static func times(_ request: Request) -> (responded: Date, finished: Date) {
        let timing = templates[request.template].timing
        return (request.startedAt.addingTimeInterval(timing.0), request.startedAt.addingTimeInterval(timing.1))
    }

    private static func entry(_ request: Request, _ now: Date) -> [String: Any] {
        let template = templates[request.template]
        let times = times(request)
        let finished = times.finished <= now
        let responded = template.status != nil && times.responded <= now
        let state: String = if !finished { responded ? "receiving" : "pending" } else if template.error != nil { "failed" } else { "completed" }
        let ms: (Date) -> Int = { Int($0.timeIntervalSince(request.startedAt) * 1000) }
        return [
            "id": request.id,
            "kind": template.kind,
            "state": state,
            "error": finished ? (template.error ?? NSNull()) as Any : NSNull(),
            "method": template.method,
            "url": template.url,
            "host": template.kind == "tunnel" ? "pinned.example.net" : template.host,
            "path": template.kind == "tunnel" ? "" : template.path,
            "status": responded ? (template.status.map { $0 as Any } ?? NSNull()) : NSNull(),
            "httpVersion": template.kind == "tunnel" ? NSNull() : "HTTP/1.1",
            "mediaType": responded ? (template.responseType ?? NSNull()) as Any : NSNull(),
            "requestBodySize": template.requestBody?.utf8.count ?? 0,
            "responseBodySize": finished ? template.size : 0,
            "startedAt": time(request.startedAt),
            "timeToResponseMs": responded ? ms(times.responded) as Any : NSNull(),
            "durationMs": finished ? ms(times.finished) as Any : NSNull(),
            "conditions": request.conditions ?? NSNull(),
        ]
    }

    private static func headers(_ headers: [(String, String)]) -> [[String: String]] {
        headers.map { ["name": $0.0, "value": $0.1] }
    }

    private static func body(_ text: String?, type: String?, maxBytes: Int, truncated: Bool = false) -> [String: Any]? {
        guard let text else { return nil }
        let data = Data(text.utf8)
        let binary = type == "font/woff2"
        let shown = binary ? Data() : data.prefix(maxBytes)
        return [
            "size": data.count,
            "mediaType": type ?? NSNull(),
            "captureTruncated": truncated,
            "kind": data.isEmpty ? "empty" : binary ? "binary" : "text",
            "shownBytes": shown.count,
            "cut": !binary && shown.count < data.count,
            "text": binary ? NSNull() : String(decoding: shown, as: UTF8.self),
        ]
    }

    private struct Preset {
        var id, title: String
        var latency: Int
        var down, up: Int?
        var failure: Int
        var offline: Bool
    }

    private static let presets = [
        Preset(id: "wifi", title: "Wi-Fi", latency: 0, failure: 0, offline: false),
        Preset(id: "lte", title: "Good 4G (LTE)", latency: 50, down: 20_000, up: 5_000, failure: 0, offline: false),
        Preset(id: "3g", title: "3G", latency: 100, down: 780, up: 330, failure: 0, offline: false),
        Preset(id: "edge", title: "Edge", latency: 400, down: 240, up: 200, failure: 0, offline: false),
        Preset(id: "very-bad", title: "Very Bad Network", latency: 500, down: 1_000, up: 1_000, failure: 10, offline: false),
        Preset(id: "offline", title: "Offline", latency: 0, failure: 0, offline: true),
    ]

    private static func conditions(label: String, latency: Int, down: Int?, up: Int?, failure: Int, offline: Bool, hosts: [String]) -> [String: Any] {
        var parts: [String] = []
        if offline { parts.append("offline") }
        if latency > 0 { parts.append("\(latency) ms latency") }
        if let down { parts.append("\(down) kbit/s down") }
        if let up { parts.append("\(up) kbit/s up") }
        if failure > 0 { parts.append("\(failure)% of requests fail") }
        if !hosts.isEmpty { parts.append("only \(hosts.joined(separator: ", "))") }
        return [
            "label": label, "latencyMs": latency, "downloadKbps": down ?? NSNull(), "uploadKbps": up ?? NSNull(),
            "failurePercent": failure, "offline": offline, "hosts": hosts,
            "summary": "\(label)" + (parts.isEmpty ? "" : " (\(parts.joined(separator: ", ")))"),
        ]
    }

    /// A small picture for the image request: a rounded square in two colors.
    private static let png: Data = {
        let size = 96
        guard let context = CGContext(
            data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return Data() }
        context.setFillColor(CGColor(srgbRed: 0.2, green: 0.45, blue: 0.95, alpha: 1))
        context.addPath(CGPath(roundedRect: CGRect(x: 0, y: 0, width: size, height: size), cornerWidth: 20, cornerHeight: 20, transform: nil))
        context.fillPath()
        context.setFillColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.9))
        context.fillEllipse(in: CGRect(x: 28, y: 44, width: 40, height: 40))
        context.fill(CGRect(x: 18, y: 10, width: 60, height: 28))
        guard let image = context.makeImage() else { return Data() }
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else { return Data() }
        CGImageDestinationAddImage(destination, image, nil)
        CGImageDestinationFinalize(destination)
        return data as Data
    }()

    private static func time(_ date: Date) -> String {
        date.formatted(.iso8601WithFractions)
    }

    private static func json(_ value: Any) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .withoutEscapingSlashes]) else {
            return "{}"
        }
        return String(decoding: data, as: UTF8.self)
    }
}

private extension FormatStyle where Self == Date.ISO8601FormatStyle {
    static var iso8601WithFractions: Date.ISO8601FormatStyle {
        Date.ISO8601FormatStyle(includingFractionalSeconds: true, timeZone: .gmt)
    }
}

private extension ParseStrategy where Self == Date.ISO8601FormatStyle {
    static var iso8601WithFractions: Date.ISO8601FormatStyle {
        Date.ISO8601FormatStyle(includingFractionalSeconds: true, timeZone: .gmt)
    }
}
