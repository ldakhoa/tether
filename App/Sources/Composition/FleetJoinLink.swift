import Foundation
import TetherHubLink
import TetherRemoteHost

/// The link that adds this Mac to a fleet, from Add computer on the fleet page or
/// `tether hub host add`: `https://fleet.example.com/join-mac#<secret>`. It works once, within an
/// hour, and stands for a host token.
struct FleetJoinLink: Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    let origin: String
    private let secret: String

    /// Reads a link, or the whole command it is shown in.
    init(_ text: String) throws {
        let invalid = RemoteRefusal(
            "This is not a link that adds a Mac. Copy the whole command that Add computer shows on the fleet page."
        )
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        for command in ["tether join ", "tether-fleet join "] where text.hasPrefix(command) {
            text.removeFirst(command.count)
        }
        text = text.trimmingCharacters(in: .whitespacesAndNewlines.union(CharacterSet(charactersIn: "'\"")))
        let parts = text.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        let page = "/join-mac"
        guard parts.count == 2, parts[0].hasSuffix(page), !parts[1].isEmpty,
              parts[1].allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }) else {
            throw invalid
        }
        origin = try HubLink.origin(of: String(parts[0].dropLast(page.count)))
        secret = String(parts[1])
    }

    var description: String { origin }
    var debugDescription: String { description }

    /// Asks the hub for the token. The hub takes the link once, so a lost answer needs a new one.
    func exchange(configuration: URLSessionConfiguration = .ephemeral) async throws -> String {
        guard let url = URL(string: origin + "/api/v1/hosts/join") else {
            throw RemoteRefusal("The hub’s address in this link is not valid.")
        }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 30)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(["secret": secret])
        let session = URLSession(configuration: configuration, delegate: NoRedirects(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw RemoteRefusal(
                "Could not use the link: \(error.localizedDescription) If it is refused the next time, ask for a new one."
            )
        }
        return try Self.token(status: (response as? HTTPURLResponse)?.statusCode ?? 0, answer: data)
    }

    /// Reads the hub's answer.
    static func token(status: Int, answer: Data) throws -> String {
        struct Joined: Decodable { let token: String }
        struct Refused: Decodable { let error: String }
        switch status {
        case 200:
            guard let joined = try? JSONDecoder().decode(Joined.self, from: answer) else {
                throw RemoteRefusal("The hub’s answer to the link was not understood. Update Tether on this Mac.")
            }
            return joined.token
        case 404:
            throw RemoteRefusal("This hub knows no such links. Update it, or join with a host token.")
        default:
            // The hub's own words, as one plain line.
            let said = (try? JSONDecoder().decode(Refused.self, from: answer))?.error ?? ""
            let line = said.components(separatedBy: .controlCharacters).joined(separator: " ").prefix(300)
            throw RemoteRefusal(line.isEmpty ? "The hub refused the link with status \(status)." : String(line))
        }
    }
}

/// The secret goes to the hub in the link and to no other address.
private final class NoRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest
    ) async -> URLRequest? { nil }
}
