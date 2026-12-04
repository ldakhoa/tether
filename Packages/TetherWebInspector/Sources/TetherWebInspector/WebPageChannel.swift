import Foundation
import Synchronization

/// A raw inspector connection to one page, for a full inspector front end: messages go to the page
/// as the front end wrote them and come back as the page sent them, `Target` domain included.
/// A large message the page splits is joined before it is delivered.
///
/// The channel shares the page's connection with sessions opened on the same page by the same
/// service (a page takes one inspector connection at a time); see `PageLink`.
public protocol WebPageChannel: AnyObject, Sendable {
    var page: WebInspectorPage { get }
    /// The page's messages (JSON text), until the page goes away or the channel closes. One reader.
    var messages: AsyncStream<String> { get }
    /// Why the channel closed (`pageClosed` when the page or its app went away); nil while open.
    var closeReason: WebInspectorError? { get }
    /// Sends one inspector protocol command (JSON text with an `id` and a `method`).
    func send(_ message: String) throws
    /// Detaches from the page.
    func close() async
}

final class LiveWebPageChannel: WebPageChannel {
    let page: WebInspectorPage
    let messages: AsyncStream<String>
    private let continuation: AsyncStream<String>.Continuation
    private let member: PageLink.Member
    private let reason = Mutex<WebInspectorError?>(nil)

    init(link: PageLink) {
        page = link.page
        // The Web Inspector holds node ids for as long as it is open; see `PageLink`.
        member = link.member(defersDocumentUpdates: true)
        (messages, continuation) = AsyncStream<String>.makeStream(bufferingPolicy: .unbounded)
        let continuation = continuation
        member.join(
            receive: { json in continuation.yield(String(decoding: json, as: UTF8.self)) },
            closed: { [weak self] error in
                self?.reason.withLock { if $0 == nil { $0 = error } }
                continuation.finish()
            })
    }

    var closeReason: WebInspectorError? { reason.withLock { $0 } }

    func send(_ message: String) throws {
        try member.send(Data(message.utf8))
    }

    func close() async {
        await member.leave()
    }
}
