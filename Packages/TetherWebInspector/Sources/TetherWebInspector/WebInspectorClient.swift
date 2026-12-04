import Foundation
import Synchronization

/// Talks to the web inspector service of booted simulators. Each listing uses a short-lived
/// connection; each attached session keeps its own.
public final class WebInspectorClient: WebInspectorService {
    public struct Options: Sendable {
        /// Connecting and the service's first replies.
        public var timeout: Duration
        /// How long each application gets to send its pages; one that does not answer is listed
        /// without pages and marked `listingTimedOut`.
        public var listingTimeout: Duration
        /// Each inspector protocol command.
        public var commandTimeout: Duration
        /// Sees every raw message body (`"in"` or `"out"`, the property list), for capturing fixtures.
        public var recorder: (@Sendable (String, Data) -> Void)?

        public init(
            timeout: Duration = .seconds(5), listingTimeout: Duration = .seconds(2),
            commandTimeout: Duration = .seconds(10), recorder: (@Sendable (String, Data) -> Void)? = nil
        ) {
            self.timeout = timeout
            self.listingTimeout = listingTimeout
            self.commandTimeout = commandTimeout
            self.recorder = recorder
        }
    }

    private let locator: any WebInspectorSocketLocator
    private let options: Options
    /// The connection to each page with a session or channel open, shared by all of them.
    private let links = Mutex<[String: Task<PageLink, any Error>]>([:])

    public init(locator: any WebInspectorSocketLocator = SimulatorSocketLocator(), options: Options = Options()) {
        self.locator = locator
        self.options = options
    }

    /// Connects, introduces this client and returns the applications the service knows.
    private func connect(to device: WebInspectorDevice) async throws -> (RWIConnection, [WebInspectorApplicationRecord])
    {
        let path = try await locator.socketPath(for: device)
        let connection = try await RWIConnection.open(path: path, timeout: options.timeout, recorder: options.recorder)
        do {
            // The simulator's service answers the introduction with `_rpc_reportCurrentState:`, the
            // application list and the automation driver list. Ask again if the list does not come.
            let list: InboundMessage
            do {
                list = try await connection.exchange(
                    .reportIdentifier(connection: connection.identifier), timeout: options.timeout,
                    operation: "the application list", match: Self.isApplicationList)
            } catch WebInspectorError.timedOut {
                list = try await connection.exchange(
                    .getConnectedApplications(connection: connection.identifier), timeout: options.timeout,
                    operation: "the application list", match: Self.isApplicationList)
            }
            guard case .applicationList(let applications) = list else { throw WebInspectorError.disconnected }
            return (connection, applications)
        } catch {
            connection.close()
            throw error
        }
    }

    private static func isApplicationList(_ message: InboundMessage) -> Bool {
        if case .applicationList = message { true } else { false }
    }

    public func listing(on device: WebInspectorDevice) async throws -> WebInspectorListing {
        let (connection, applications) = try await connect(to: device)
        defer { connection.close() }
        let listings = await pages(of: applications, over: connection)
        return WebInspectorListing.make(
            device: device, applications: applications, listings: listings.compactMapValues { $0 },
            timedOut: Set(listings.filter { $0.value == nil }.keys))
    }

    /// Each application's pages; nil for one that did not answer.
    private func pages(of applications: [WebInspectorApplicationRecord], over connection: RWIConnection) async
        -> [String: [WebInspectorPageRecord]?]
    {
        let timeout = options.listingTimeout
        return await withTaskGroup(of: (String, [WebInspectorPageRecord]?).self) { group in
            for application in applications {
                let identifier = application.identifier
                group.addTask {
                    let reply = try? await connection.exchange(
                        .getListing(connection: connection.identifier, application: identifier), timeout: timeout,
                        operation: "the pages of \(identifier)"
                    ) { if case .listing(identifier, _) = $0 { true } else { false } }
                    guard case .listing(_, let pages) = reply else { return (identifier, nil) }
                    return (identifier, pages)
                }
            }
            var result: [String: [WebInspectorPageRecord]?] = [:]
            for await (identifier, pages) in group { result[identifier] = pages }
            return result
        }
    }

    public func attach(to page: WebInspectorPage) async throws -> any WebPageSession {
        let link = try await link(to: page)
        return try await LiveWebPageSession.attach(
            page: page, link: link, timeout: options.timeout, commandTimeout: options.commandTimeout)
    }

    public func openChannel(to page: WebInspectorPage) async throws -> any WebPageChannel {
        LiveWebPageChannel(link: try await link(to: page))
    }

    /// The page's open link, or a new one. Links are made one at a time per page: the page would
    /// ignore a second attachment.
    private func link(to page: WebInspectorPage) async throws -> PageLink {
        let key = "\(page.device.udid)/\(page.id)"
        let task = links.withLock { links -> Task<PageLink, any Error> in
            if let existing = links[key] { return existing }
            let task = Task { try await self.makeLink(to: page, key: key) }
            links[key] = task
            return task
        }
        do {
            let link = try await task.value
            if !link.isClosed { return link }
        } catch {
            links.withLock { if $0[key] == task { $0[key] = nil } }
            throw error
        }
        // Closed since: forget it and make another.
        links.withLock { if $0[key] == task { $0[key] = nil } }
        return try await self.link(to: page)
    }

    private func makeLink(to page: WebInspectorPage, key: String) async throws -> PageLink {
        let (connection, applications) = try await connect(to: page.device)
        do {
            guard applications.contains(where: { $0.identifier == page.applicationIdentifier }) else {
                throw WebInspectorError.pageNotFound(page.id)
            }
            // A page that another inspector holds ignores this one; say so instead of timing out.
            let application = page.applicationIdentifier
            let reply = try? await connection.exchange(
                .getListing(connection: connection.identifier, application: application),
                timeout: options.listingTimeout, operation: "the pages of \(application)"
            ) { if case .listing(application, _) = $0 { true } else { false } }
            if case .listing(_, let pages) = reply {
                guard let record = pages.first(where: { $0.identifier == page.pageIdentifier }) else {
                    throw WebInspectorError.pageNotFound(page.id)
                }
                if record.connectionIdentifier != nil { throw WebInspectorError.pageInUse }
            }
            let link = PageLink(page: page, connection: connection) { [weak self] in
                self?.links.withLock { _ = $0.removeValue(forKey: key) }
            }
            try link.start()
            return link
        } catch {
            connection.close()
            throw error
        }
    }
}
