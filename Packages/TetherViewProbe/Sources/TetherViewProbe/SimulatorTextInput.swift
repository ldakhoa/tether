import Foundation

public enum SimulatorTextInput {
    public enum Outcome: String, Decodable, Sendable {
        case changed, identical, unchanged, refused, unsupported, unavailable, unknown
        /// The probe recorded the focused field for a later replacement. No text was sent.
        case ready
        /// The Mac could not establish a connection to the selected app before sending the edit.
        case helperUnavailable
    }

    private static var folder: ViewProbeSocketFolder {
        ViewProbeSocketFolder(root: FileManager.default.temporaryDirectory.appending(path: "tether-typing", directoryHint: .isDirectory))
    }

    public static func launchEnvironment(
        simulator: String, bundleID: String, library: URL, merging environment: [String: String]
    ) throws -> [String: String] {
        let directory = try folder.prepare(for: .simulator(simulator))
        var result = ViewProbeEnvironment.merged(environment, library: library, socketDirectory: directory, bundleIdentifier: bundleID)
        result["TETHER_VIEWPROBE_TYPING_HOST"] = String(ProcessInfo.processInfo.processIdentifier)
        return result
    }

    public static func prepareReplacement(
        simulator: String, bundleID: String, processID: Int32, web: Bool, focus: String
    ) async -> Outcome {
        await prepareReplacement(simulator: simulator, bundleID: bundleID, processID: processID,
                                 folder: folder, web: web, focus: focus)
    }

    static func prepareReplacement(
        simulator: String, bundleID: String, processID: Int32, folder: ViewProbeSocketFolder, web: Bool, focus: String
    ) async -> Outcome {
        let outcome = await request("prepareReplacement", simulator: simulator, bundleID: bundleID, processID: processID,
                                    folder: folder, web: web, focus: focus, text: nil)
        switch outcome {
        case .ready, .unavailable, .helperUnavailable, .unsupported, .refused: return outcome
        default: return .unknown
        }
    }

    public static func insert(_ text: String, simulator: String, bundleID: String, processID: Int32,
                              web: Bool = false, replace: Bool = false, focus: String? = nil) async -> Outcome {
        await insert(text, simulator: simulator, bundleID: bundleID, processID: processID,
                     folder: folder, web: web, replace: replace, focus: focus)
    }

    static func insert(
        _ text: String, simulator: String, bundleID: String, processID: Int32,
        folder: ViewProbeSocketFolder, web: Bool = false, replace: Bool = false, focus: String? = nil
    ) async -> Outcome {
        guard replace || (!text.isEmpty && focus == nil), text.utf8.count <= 262144 else { return .unavailable }
        // An older probe must refuse replacement, never treat it as an ordinary insertion.
        let method = focus != nil ? "replaceFocusedText" : replace ? "replaceText" : "insertText"
        let outcome = await request(method, simulator: simulator, bundleID: bundleID, processID: processID,
                                    folder: folder, web: web, focus: focus, text: text)
        return outcome == .ready ? .unknown : outcome
    }

    private static func request(
        _ method: String, simulator: String, bundleID: String, processID: Int32, folder: ViewProbeSocketFolder,
        web: Bool, focus: String?, text: String?
    ) async -> Outcome {
        guard !Task.isCancelled, processID > 0 else { return .unavailable }
        var params: [String: ProbeJSON] = ["web": .bool(web)]
        if let focus {
            guard UUID(uuidString: focus)?.uuidString == focus else { return .unavailable }
            params["focus"] = .string(focus)
        }
        if let text { params["text"] = .string(text) }
        let path = folder.socketPath(for: .simulator(simulator), processID: processID)
        guard let connection = try? await ProbeConnection.open(
            path: path, timeout: .seconds(1), maximumFrameLength: 16384, expectedPID: processID
        ) else { return .helperUnavailable }
        defer { connection.close() }
        guard let handshake = try? await connection.request(
            "hello", params: ["protocol": .object(["min": .int(1), "max": .int(1)])],
            timeout: .seconds(1), operation: "hello"),
            handshake.error == nil, let hello = try? handshake.result(WireHello.self),
            hello.typingOnly == true, hello.protocol == 1, hello.processID == processID,
            hello.simulatorUDID?.caseInsensitiveCompare(simulator) == .orderedSame,
            hello.bundleIdentifier == bundleID, !Task.isCancelled else { return .helperUnavailable }
        guard let response = try? await connection.request(
            method, params: params, timeout: .seconds(3), operation: "typing"),
            response.error == nil, response.attachment.isEmpty,
            let reply = try? response.result([String: Outcome].self), reply.count == 1,
            let status = reply["status"], status != .helperUnavailable else { return .unknown }
        return status
    }
}
