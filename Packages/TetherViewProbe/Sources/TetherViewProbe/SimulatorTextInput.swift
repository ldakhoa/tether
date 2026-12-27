import Foundation

public enum SimulatorTextInput {
    public enum Outcome: String, Decodable, Sendable {
        case changed, identical, unchanged, refused, unsupported, unavailable, unknown
    }

    private struct Reply: Decodable {
        let status: Outcome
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

    public static func insert(_ text: String, simulator: String, bundleID: String, processID: Int32,
                              web: Bool = false, replace: Bool = false) async -> Outcome {
        await insert(text, simulator: simulator, bundleID: bundleID, processID: processID, folder: folder, web: web, replace: replace)
    }

    static func insert(_ text: String, simulator: String, bundleID: String, processID: Int32,
                       folder: ViewProbeSocketFolder, web: Bool = false, replace: Bool = false) async -> Outcome {
        guard !Task.isCancelled, processID > 0, replace || !text.isEmpty, text.utf8.count <= 262144 else { return .unavailable }
        let path = folder.socketPath(for: .simulator(simulator), processID: processID)
        guard let connection = try? await ProbeConnection.open(
            path: path, timeout: .seconds(1), maximumFrameLength: 16384, expectedPID: processID
        ) else { return .unavailable }
        defer { connection.close() }
        guard let handshake = try? await connection.request(
            "hello", params: ["protocol": .object(["min": .int(1), "max": .int(1)])],
            timeout: .seconds(1), operation: "hello"),
            let hello = try? handshake.result(WireHello.self),
            hello.typingOnly == true, hello.protocol == 1, hello.processID == processID,
            hello.simulatorUDID?.caseInsensitiveCompare(simulator) == .orderedSame,
            hello.bundleIdentifier == bundleID, !Task.isCancelled else { return .unavailable }
        // An older probe must refuse replacement, never treat it as an ordinary insertion.
        let method = replace ? "replaceText" : "insertText"
        let measure = ProcessInfo.processInfo.environment["TETHER_SIM_CHECK_KEYBOARD_START"] == "1"
        let began = ContinuousClock.now
        guard let response = try? await connection.request(
            method, params: ["text": .string(text), "web": .bool(web)], timeout: .seconds(3), operation: "typing"),
            let reply = try? response.result(Reply.self) else {
            if measure { print("Edit timing", method, web, "no reply", began.duration(to: .now)) }
            return .unknown
        }
        if measure { print("Edit timing", method, web, reply.status.rawValue, began.duration(to: .now)) }
        return reply.status
    }
}
