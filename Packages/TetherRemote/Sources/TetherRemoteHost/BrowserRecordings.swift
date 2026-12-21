#if os(macOS)
import Foundation
import Security
import Synchronization

/// Recordings made from a paired browser, and the movies handed to it.
///
/// A browser records with `start_recording` and `stop_recording`, which take no arguments: the
/// movie goes to Tether's recordings folder under the name Tether gives it, and stays there after
/// the browser has it, as a recording made on the Mac does. The core answers a browser's
/// `stop_recording` with the sentence to show and the movie's path (`recording_answer` in
/// `tether_core::tools::remote`). The path never reaches the browser: when the paired browser that
/// started the recording is the one stopping it, the movie is offered to that browser connection
/// as a download (`BrowserDownloads`), and the answer carries the download's reference, the file's
/// name and its size. Any other browser, or one stopping a recording the Mac or an agent started,
/// is only told that the recording was saved on the Mac.
///
/// On a Mac that keeps device sessions, a recording belongs to the session that started it: only
/// a stop in that same session is offered the movie. A recording the session leaves running is
/// stopped when the session ends, before anyone else gets the device, and its movie stays on the
/// Mac, offered to nobody (`stopLeftRunning`). A recording is told apart by the movie it writes,
/// when the runner can say which recording runs (`RemoteRecordingLookup`): one that stopped some
/// other way (at the Mac, by an agent, with the device) is never confused with one started since.
final class BrowserRecordings: Sendable {
    private struct Owner: Equatable {
        let clientID: String
        /// The device session the recording was started in, on a Mac that keeps sessions.
        let session: UUID?
        /// The movie the recording writes, when the runner can tell.
        var file: URL?

        func started(_ caller: Owner) -> Bool { clientID == caller.clientID && session == caller.session }

        /// Whether `other` is this recording's movie. Without a movie to compare, any is.
        func writes(_ other: URL?) -> Bool {
            guard let file, let other else { return true }
            return BrowserRecordings.same(file, other)
        }
    }

    /// Device id to who started its recording.
    private let owners = Mutex<[String: Owner]>([:])
    /// One start or stop per device up to and including its report to the session.
    private let operations = Mutex<Set<String>>([])
    let downloads: BrowserDownloads

    func beginOperation(on device: String) throws {
        guard operations.withLock({ $0.insert(device).inserted }) else {
            throw RemoteToolRefusal("A recording is already starting or stopping for this device.")
        }
    }

    func endOperation(on device: String) {
        operations.withLock { _ = $0.remove(device) }
    }

    init(downloads: BrowserDownloads) {
        self.downloads = downloads
    }

    /// Runs one browser call through `runner`, noting who starts a recording and answering a
    /// stop in the browser's terms. `session` is the connection the call came on, `deviceSession`
    /// the device session it belongs to on a Mac that keeps them, and `lookup` the runner's way
    /// of saying which recording runs, if it has one.
    func run(
        _ call: RemoteToolCall, session: UUID, deviceSession: UUID? = nil, lookup: (any RemoteRecordingLookup)? = nil,
        next: () async throws -> RemoteToolOutput
    ) async throws -> RemoteToolOutput {
        let caller = Owner(clientID: call.clientID, session: deviceSession)
        switch call.tool {
        case "start_recording":
            let before = await Self.running(on: call.deviceID, lookup)
            func remember(_ file: URL?) {
                owners.withLock { $0[call.deviceID] = Owner(clientID: caller.clientID, session: deviceSession, file: file) }
            }
            let output: RemoteToolOutput
            try Task.checkCancellation()
            do {
                output = try await next()
            } catch {
                // A call can time out while the recorder is starting. Its receipt survives the
                // timeout. Only runners without receipts use the change in their own status.
                if let receipt = call.startReceipt?.confirmed {
                    if let file = receipt.movie { remember(file) }
                } else if deviceSession != nil, let before, let now = await Self.running(on: call.deviceID, lookup),
                          let file = now, before.map({ Self.same($0, file) }) != true {
                    remember(file)
                }
                throw error
            }
            if let receipt = call.startReceipt?.confirmed {
                if let file = receipt.movie { remember(file) }
            } else if !output.isError {
                remember(await Self.running(on: call.deviceID, lookup) ?? nil)
            }
            return output
        case "stop_recording":
            let output = try await next()
            guard !output.isError else { return output }
            let owner = owners.withLock { $0.removeValue(forKey: call.deviceID) }
            let stopped = Self.file(in: output.text)
            let owned = owner.map { $0.started(caller) && $0.writes(stopped) } ?? false
            return answer(output.text, owned: owned, session: session)
        default:
            return try await next()
        }
    }

    /// Stops the recording the device session `session` started on `deviceID`, once that session
    /// has ended, with `stop`, if it still runs. The movie stays on the Mac and is offered to
    /// nobody. Does nothing when the recording already stopped another way, or the one running
    /// now is someone else's. Throws when the session's recording still runs after the stop.
    func stopLeftRunning(
        on deviceID: String, by session: UUID, lookup: (any RemoteRecordingLookup)? = nil,
        _ stop: (URL?) async throws -> RemoteToolOutput
    ) async throws {
        guard let owner = owners.withLock({ $0[deviceID] }), owner.session == session else { return }
        func forget() { owners.withLock { if $0[deviceID] == owner { $0[deviceID] = nil } } }
        guard let lookup else {
            // Only the demo runner has no recording service shared with the Mac.
            let output = try await stop(owner.file)
            guard !output.isError else { throw RemoteToolRefusal("Could not finish the session recording.") }
            return forget()
        }
        guard let file = owner.file else {
            guard try await lookup.runningRecording(on: deviceID) == nil else {
                throw RemoteToolRefusal("Could not identify the session recording.")
            }
            return forget()
        }
        func stillRuns() async throws -> Bool {
            try await lookup.runningRecording(on: deviceID).map { Self.same(file, $0) } ?? false
        }
        guard try await stillRuns() else { return forget() }
        _ = try? await stop(file)
        if try await stillRuns() { throw RemoteToolRefusal("The recording still runs.") }
        forget()
    }

    /// What runs on `deviceID` by `lookup`: nil when there is no lookup or it cannot tell, and
    /// `.some(nil)` when nothing runs.
    private static func running(on deviceID: String, _ lookup: (any RemoteRecordingLookup)?) async -> URL?? {
        guard let lookup else { return nil }
        do { return .some(try await lookup.runningRecording(on: deviceID)) } catch { return nil }
    }

    private static func same(_ one: URL, _ other: URL) -> Bool {
        one.standardizedFileURL.path == other.standardizedFileURL.path
    }

    /// The movie a stop's answer names.
    private static func file(in text: String) -> URL? {
        let reply = (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any]
        guard let path = reply?["file"] as? String, path.hasPrefix("/") else { return nil }
        return URL(filePath: path)
    }

    /// The browser's answer to a stop the core answered with `text`.
    func answer(_ text: String, owned: Bool, session: UUID) -> RemoteToolOutput {
        let reply = (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any]
        let message = reply?["message"] as? String ?? "Saved the recording."
        if owned, let path = reply?["file"] as? String, path.hasPrefix("/"),
           let offer = downloads.offer(URL(filePath: path), to: session) {
            return Self.json([
                "message": message,
                "download": ["path": offer.path, "name": offer.name, "size": offer.size, "type": offer.contentType],
            ])
        }
        let onTheMac = message.hasSuffix(".") ? message.dropLast() + " on the Mac." : message + " on the Mac."
        return Self.json(["message": onTheMac])
    }

    private static func json(_ object: [String: Any]) -> RemoteToolOutput {
        let data = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data()
        return RemoteToolOutput(text: String(decoding: data, as: UTF8.self))
    }
}

/// Files the host made for one browser connection, which that connection may download once over
/// HTTP from the page's own server (`GET /downloads/<reference>`, see `WebClientServer`).
///
/// A browser download cannot carry the connection's keys, so the reference is what proves it: 32
/// random bytes, told only to the connection the file is for, over its encrypted channel. It is
/// good for one download, for `lifetime`, and only while that connection stays open. The browser
/// never names a file: anything that is not a reference this store gave out gets 404, and the
/// store only ever holds files the host itself offered.
final class BrowserDownloads: Sendable {
    /// The path the page asks under, relative to the page.
    static let pathPrefix = "downloads/"
    /// How long a reference stays good.
    static let lifetime: Duration = .seconds(15 * 60)
    /// The most downloads one connection may have waiting; offering another drops the oldest.
    static let maxPerSession = 8
    /// How many characters a reference has: 32 bytes in unpadded base64url.
    static let referenceLength = 43

    struct Download: Sendable {
        var file: URL
        var name: String
        var contentType: String
        var size: Int
        var session: UUID
        var expires: ContinuousClock.Instant
    }

    /// What the browser is told about a file it may download.
    struct Offer: Sendable, Equatable {
        /// `downloads/<reference>`, relative to the page.
        var path: String
        var name: String
        var size: Int
        var contentType: String
    }

    private struct State {
        var downloads: [String: Download] = [:]
        var order: [String] = []
    }

    private let state = Mutex(State())
    private let clock: @Sendable () -> ContinuousClock.Instant

    init(clock: @escaping @Sendable () -> ContinuousClock.Instant = { .now }) {
        self.clock = clock
    }

    /// Offers the regular file at `file` to the connection `session`, or returns nil when there
    /// is no such file.
    func offer(_ file: URL, to session: UUID) -> Offer? {
        let file = file.standardizedFileURL
        guard let values = try? file.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]),
              values.isRegularFile == true, let size = values.fileSize,
              let reference = Self.newReference()
        else { return nil }
        let name = file.lastPathComponent
        let contentType = Self.contentType(forExtension: file.pathExtension)
        let now = clock()
        state.withLock { state in
            state.order.removeAll { reference in
                guard let download = state.downloads[reference], download.expires > now else {
                    state.downloads[reference] = nil
                    return true
                }
                return false
            }
            let mine = state.order.filter { state.downloads[$0]?.session == session }
            for old in mine.prefix(max(0, mine.count - Self.maxPerSession + 1)) {
                state.downloads[old] = nil
                state.order.removeAll { $0 == old }
            }
            state.downloads[reference] = Download(
                file: file, name: name, contentType: contentType, size: size, session: session, expires: now + Self.lifetime
            )
            state.order.append(reference)
        }
        return Offer(path: Self.pathPrefix + reference, name: name, size: size, contentType: contentType)
    }

    /// The download `reference` names, taken out of the store so it cannot be used again; nil for
    /// anything else, an expired reference included.
    func claim(_ reference: some StringProtocol) -> Download? {
        guard Self.isReference(reference) else { return nil }
        let key = String(reference)
        let now = clock()
        return state.withLock { state in
            guard let download = state.downloads.removeValue(forKey: key) else { return nil }
            state.order.removeAll { $0 == key }
            return download.expires > now ? download : nil
        }
    }

    /// Forgets every download offered to `session`, which has closed.
    func sessionEnded(_ session: UUID) {
        state.withLock { state in
            for (reference, download) in state.downloads where download.session == session {
                state.downloads[reference] = nil
            }
            state.order.removeAll { state.downloads[$0] == nil }
        }
    }

    /// How many downloads are waiting. For tests.
    var count: Int { state.withLock { $0.downloads.count } }

    /// Whether `text` has the form of a reference: `referenceLength` base64url characters.
    static func isReference(_ text: some StringProtocol) -> Bool {
        text.utf8.count == referenceLength && text.utf8.allSatisfy { byte in
            (UInt8(ascii: "A")...UInt8(ascii: "Z")).contains(byte) || (UInt8(ascii: "a")...UInt8(ascii: "z")).contains(byte)
                || (UInt8(ascii: "0")...UInt8(ascii: "9")).contains(byte) || byte == UInt8(ascii: "-") || byte == UInt8(ascii: "_")
        }
    }

    private static func newReference() -> String? {
        var bytes = [UInt8](repeating: 0, count: 32)
        guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else { return nil }
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    static func contentType(forExtension pathExtension: String) -> String {
        switch pathExtension.lowercased() {
        case "mp4", "m4v": "video/mp4"
        case "mov": "video/quicktime"
        default: "application/octet-stream"
        }
    }

    /// `Content-Disposition` for saving as `name`: an ASCII fallback and the name itself
    /// (RFC 6266, RFC 8187).
    static func contentDisposition(_ name: String) -> String {
        let fallback = String(name.unicodeScalars.map { scalar in
            scalar.isASCII && scalar.value >= 0x20 && scalar != "\"" && scalar != "\\" && scalar.value != 0x7F
                ? Character(scalar) : "_"
        })
        var allowed = CharacterSet.alphanumerics.intersection(CharacterSet(charactersIn: Unicode.Scalar(0)..<Unicode.Scalar(0x80)))
        allowed.insert(charactersIn: "!#$&+-.^_`|~")
        let encoded = name.addingPercentEncoding(withAllowedCharacters: allowed) ?? fallback
        return "attachment; filename=\"\(fallback)\"; filename*=UTF-8''\(encoded)"
    }
}
#endif
