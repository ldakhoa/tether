import Foundation

enum BookingResult: Equatable, Sendable {
    case confirmed(code: String)
    case rejected(status: Int?)
    case offline
}

/// The body of `POST /bookings` to `server.py`.
struct BookingRequest: Encodable {
    let listingId = "lakeside-cabin"
    let checkIn = "2027-06-12"
    let checkOut = "2027-06-15"
    let guests = 2
    let total = 384
    let currency = "USD"
    let platform = "ios"
    let attempt: Int
}

struct BookingConfirmation: Decodable {
    let id: String
}

/// Decides a booking: inside the app from the scenario, or by `server.py` when one is given.
enum BookingClient {
    static let defaultCode = "LK-2048"

    static func book(options: DemoOptions, attempt: Int) async -> BookingResult {
        if options.scenario == .offline && attempt == 1 {
            try? await Task.sleep(for: .milliseconds(900))
            return .offline
        }
        guard let server = options.server else {
            try? await Task.sleep(for: options.scenario == .slow ? .seconds(3) : .milliseconds(800))
            return options.scenario == .reject ? .rejected(status: nil) : .confirmed(code: defaultCode)
        }
        var request = URLRequest(url: server.appending(path: "bookings"), timeoutInterval: 10)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("ios", forHTTPHeaderField: "X-Lakeside-Platform")
        request.setValue(options.scenario.rawValue, forHTTPHeaderField: "X-Lakeside-Scenario")
        request.setValue(String(attempt), forHTTPHeaderField: "X-Lakeside-Attempt")
        request.httpBody = try? JSONEncoder().encode(BookingRequest(attempt: attempt))
        do {
            let (data, response) = try await URLSession.shared.data(for: request)
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            guard (200..<300).contains(status) else { return .rejected(status: status) }
            let code = (try? JSONDecoder().decode(BookingConfirmation.self, from: data))?.id
            return .confirmed(code: code ?? defaultCode)
        } catch {
            return .offline
        }
    }
}
