import Foundation

/// One booking that succeeded, as kept in `Documents/trips.json`.
struct SavedTrip: Codable, Equatable, Sendable {
    var id: String
    var listing: String
    var dates: String
    var total: Int
    /// When it was booked, ISO 8601 in UTC.
    var bookedAt: String
}

/// `Documents/trips.json`, a JSON array of the bookings that succeeded, kept only with
/// `-LakesideRemember YES`.
enum TripStore {
    static var url: URL {
        URL.documentsDirectory.appending(path: "trips.json")
    }

    static func read() -> [SavedTrip] {
        guard let data = try? Data(contentsOf: url) else { return [] }
        return (try? JSONDecoder().decode([SavedTrip].self, from: data)) ?? []
    }

    /// Appends a booking and returns how many the file now holds.
    @discardableResult
    static func append(code: String) -> Int {
        var trips = read()
        trips.append(
            SavedTrip(
                id: code, listing: "Lakeside Cabin", dates: "Jun 12 – 15", total: 384,
                bookedAt: Date.now.formatted(.iso8601)))
        try? FileManager.default.createDirectory(at: URL.documentsDirectory, withIntermediateDirectories: true)
        try? json(trips).write(to: url, options: .atomic)
        return trips.count
    }

    /// The file's text, written by hand so that each booking's keys keep their order (id,
    /// listing, dates, total, bookedAt), which JSONEncoder does not promise.
    private static func json(_ trips: [SavedTrip]) -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .withoutEscapingSlashes
        func quoted(_ text: String) -> String {
            (try? encoder.encode(text)).map { String(decoding: $0, as: UTF8.self) } ?? "\"\""
        }
        let items = trips.map { trip in
            """
              {
                "id": \(quoted(trip.id)),
                "listing": \(quoted(trip.listing)),
                "dates": \(quoted(trip.dates)),
                "total": \(trip.total),
                "bookedAt": \(quoted(trip.bookedAt))
              }
            """
        }
        return Data(("[\n" + items.joined(separator: ",\n") + "\n]\n").utf8)
    }

    static func erase() {
        try? FileManager.default.removeItem(at: url)
    }
}
