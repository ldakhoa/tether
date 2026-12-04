import Foundation
import UniformTypeIdentifiers
import WebKit

/// Serves the front end's folder to its web view under `tether-inspector://frontend/`, read only.
///
/// A scheme handler rather than `loadFileURL(_:allowingReadAccessTo:)`: the front end gets a real
/// origin, so its workers (formatting, heap snapshots), `localStorage` settings and IndexedDB work
/// as in Safari, and nothing outside the folder can be read, while a `file:` page could reach
/// whatever it was allowed. Requests for anything else, or for a path out of the folder, fail.
final class FrontEndSchemeHandler: NSObject, WKURLSchemeHandler {
    nonisolated static let scheme = "tether-inspector"
    nonisolated static let host = "frontend"
    nonisolated static var mainURL: URL { URL(string: "\(scheme)://\(host)/Main.html")! }

    let files: FrontEndFiles

    init(files: FrontEndFiles) {
        self.files = files
    }

    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        guard let url = task.request.url, let (data, type) = Self.response(for: url, in: files) else {
            task.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        let response = HTTPURLResponse(
            url: url, statusCode: 200, httpVersion: "HTTP/1.1",
            headerFields: ["Content-Type": type, "Content-Length": "\(data.count)", "Cache-Control": "no-cache"])!
        task.didReceive(response)
        task.didReceive(data)
        task.didFinish()
    }

    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {}

    /// The file a request names, with its content type; nil for anything outside the folder.
    nonisolated static func response(for url: URL, in files: FrontEndFiles) -> (Data, String)? {
        guard url.scheme == scheme, url.host() == host, let file = files.file(at: url.path(percentEncoded: true)),
            let data = try? Data(contentsOf: file)
        else { return nil }
        return (data, contentType(of: file))
    }

    nonisolated static func contentType(of file: URL) -> String {
        switch file.pathExtension.lowercased() {
        case "html": "text/html; charset=utf-8"
        case "js": "text/javascript; charset=utf-8"
        case "css": "text/css; charset=utf-8"
        case "svg": "image/svg+xml"
        case "json": "application/json"
        default: UTType(filenameExtension: file.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        }
    }
}
