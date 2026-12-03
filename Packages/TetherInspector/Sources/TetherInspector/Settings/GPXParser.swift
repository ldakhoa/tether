import Foundation
import TetherCore

/// Reads the points of a GPX file: its track points, or its route points when it has no track.
public enum GPXParser {
    public enum Failure: LocalizedError, Equatable, Sendable {
        /// The file is not well-formed XML or not GPX.
        case notGPX(String)
        /// A point's latitude or longitude is missing or out of range.
        case invalidPoint(line: Int)
        case noPoints

        public var errorDescription: String? {
            switch self {
            case .notGPX(let reason): "The file isn’t a GPX file (\(reason))."
            case .invalidPoint(let line): "The point on line \(line) has no valid latitude and longitude."
            case .noPoints: "The file has no track or route points."
            }
        }
    }

    public static func points(in data: Data) throws(Failure) -> [GeoLocation] {
        let delegate = Delegate()
        let parser = XMLParser(data: data)
        parser.delegate = delegate
        parser.shouldProcessNamespaces = true
        let ok = parser.parse()
        if let failure = delegate.failure { throw failure }
        guard ok else {
            let reason = parser.parserError.map { ($0 as NSError).localizedDescription } ?? "unreadable XML"
            throw .notGPX(reason)
        }
        guard delegate.sawRoot else { throw .notGPX("no <gpx> element") }
        let points = delegate.trackPoints.isEmpty ? delegate.routePoints : delegate.trackPoints
        guard !points.isEmpty else { throw .noPoints }
        return points
    }

    public static func points(at url: URL) throws -> [GeoLocation] {
        let accessing = url.startAccessingSecurityScopedResource()
        defer { if accessing { url.stopAccessingSecurityScopedResource() } }
        return try points(in: Data(contentsOf: url))
    }

    private final class Delegate: NSObject, XMLParserDelegate {
        var trackPoints: [GeoLocation] = []
        var routePoints: [GeoLocation] = []
        var sawRoot = false
        var failure: Failure?

        func parser(
            _ parser: XMLParser,
            didStartElement elementName: String,
            namespaceURI: String?,
            qualifiedName: String?,
            attributes: [String: String] = [:]
        ) {
            let name = elementName.lowercased()
            if name == "gpx" {
                sawRoot = true
                return
            }
            guard name == "trkpt" || name == "rtept" else { return }
            guard
                let latitude = attributes["lat"].flatMap({ Double($0.trimmingCharacters(in: .whitespaces)) }),
                let longitude = attributes["lon"].flatMap({ Double($0.trimmingCharacters(in: .whitespaces)) }),
                GeoLocation(latitude: latitude, longitude: longitude).isValid
            else {
                failure = .invalidPoint(line: parser.lineNumber)
                parser.abortParsing()
                return
            }
            let point = GeoLocation(latitude: latitude, longitude: longitude)
            if name == "trkpt" { trackPoints.append(point) } else { routePoints.append(point) }
        }
    }
}
