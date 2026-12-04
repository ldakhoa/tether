import Foundation

/// One line the person typed into a headless Tether's terminal.
enum HeadlessCommand: Equatable, Sendable {
    /// `y`: allow once.
    case allow(Int?)
    /// `a`: allow this tool for the rest of the run.
    case allowForRun(Int?)
    /// `d`: allow once and don't ask again for this agent and action, for a request asked every
    /// time that the person may stop being asked about.
    case dontAskAgain(Int?)
    /// `n`: deny an approval, or decline a request for the person.
    case deny(Int?)
    /// `done`: the person finished on the device.
    case done(Int?)
    /// `status`: the server, its socket and the devices.
    case status
    case quit
    case help
    /// An empty line.
    case nothing
    case unknown(String)

    /// Reads a line: a word, then maybe the number of a request (`y 2`, `y #2`). Case and spaces
    /// around the words do not matter.
    static func parse(_ line: String) -> HeadlessCommand {
        let words = line.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        guard let first = words.first else { return .nothing }
        guard words.count <= 2 else { return .unknown(line.trimmingCharacters(in: .whitespacesAndNewlines)) }
        var number: Int?
        if words.count == 2 {
            let text = words[1].hasPrefix("#") ? String(words[1].dropFirst()) : words[1]
            guard let value = Int(text), value > 0 else {
                return .unknown(line.trimmingCharacters(in: .whitespacesAndNewlines))
            }
            number = value
        }
        let answer: (Int?) -> HeadlessCommand
        switch first {
        case "y", "yes": answer = HeadlessCommand.allow
        case "a", "always": answer = HeadlessCommand.allowForRun
        case "n", "no": answer = HeadlessCommand.deny
        case "d", "dontask": answer = HeadlessCommand.dontAskAgain
        case "done": answer = HeadlessCommand.done
        case "status", "s":
            return number == nil ? .status : .unknown(line.trimmingCharacters(in: .whitespacesAndNewlines))
        case "quit", "q", "exit":
            return number == nil ? .quit : .unknown(line.trimmingCharacters(in: .whitespacesAndNewlines))
        case "help", "h", "?":
            return number == nil ? .help : .unknown(line.trimmingCharacters(in: .whitespacesAndNewlines))
        default:
            return .unknown(line.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        return answer(number)
    }

    /// The answers, for `help` and an unknown line.
    static let summary = "y allow once · a allow this tool for this run (not for requests asked every time) · d allow once and don\u{2019}t ask again for this agent (where offered) · n deny or decline · done finished on the device · status · quit. With several open requests add the number: y 2."
}
