import Foundation
import TetherCore
import TetherRemoteHost

/// `set_location`, `clear_location` and `play_route` for the demo's fake devices, checked and
/// answered in the shapes the core's tools use, so the page's Location card and route editor can
/// be tried without a simulator.
enum DemoLocation {
    /// The core's limits for `play_route`.
    static let maxRoutePoints = 500
    static let speeds = 0.1...1000.0

    static func call(_ tool: String, arguments: [String: Any], session: any DeviceSession) async -> RemoteToolOutput {
        do {
            switch tool {
            case "set_location":
                guard let place = place(arguments), place.isValid else {
                    return RemoteToolOutput(text: "set_location: latitude must be from -90 to 90 and longitude from -180 to 180.", isError: true)
                }
                try await session.setSimulatedLocation(place)
                return RemoteToolOutput(text: "Set the location of \(session.device.name) to \(describe(place)). Apps see it until clear_location.")
            case "clear_location":
                try await session.setSimulatedLocation(nil)
                return RemoteToolOutput(text: "Cleared the simulated location of \(session.device.name); it uses its own location again.")
            default:
                let points = (arguments["points"] as? [Any] ?? []).compactMap { ($0 as? [String: Any]).flatMap(place) }
                guard (2...maxRoutePoints).contains(points.count), points.allSatisfy(\.isValid) else {
                    return RemoteToolOutput(text: "play_route: points must be an array of 2 to \(maxRoutePoints) points like {\"latitude\": 37.33, \"longitude\": -122.01}.", isError: true)
                }
                let speed = (arguments["speed"] as? NSNumber)?.doubleValue ?? 10
                guard speeds.contains(speed) else {
                    return RemoteToolOutput(text: "play_route: speed must be from 0.1 to 1000 metres per second.", isError: true)
                }
                try await session.playRoute(points, speed: speed)
                return RemoteToolOutput(text: "Playing a route of \(points.count) points on \(session.device.name) at \(number(speed)) m/s, from \(describe(points[0])) to \(describe(points[points.count - 1])). set_location or clear_location stops it.")
            }
        } catch {
            return RemoteToolOutput(text: "\(tool): \(error.localizedDescription)", isError: true)
        }
    }

    private static func place(_ arguments: [String: Any]) -> GeoLocation? {
        guard let latitude = (arguments["latitude"] as? NSNumber)?.doubleValue,
              let longitude = (arguments["longitude"] as? NSNumber)?.doubleValue else { return nil }
        return GeoLocation(latitude: latitude, longitude: longitude)
    }

    private static func describe(_ place: GeoLocation) -> String {
        "\(number(place.latitude)), \(number(place.longitude))"
    }

    /// A number without a needless ".0", at most six decimals.
    static func number(_ value: Double) -> String {
        let text = String(format: "%.6f", value)
            .replacingOccurrences(of: #"\.?0+$"#, with: "", options: .regularExpression)
        return text == "-0" ? "0" : text
    }
}
