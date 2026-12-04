import Foundation

/// Help ▸ Report a Bug…: where the person files the report, and what the page starts with.
///
/// Tether sends nothing. It writes the diagnostics file where the person chooses, shows it in
/// Finder and opens the project's new-issue page in the browser with the versions filled in; the
/// person attaches the file and submits.
enum BugReport {
    /// The Info.plist key holding the new-issue page (`TETHER_NEW_ISSUE_URL` in Project.swift).
    static let infoKey = "TetherNewIssueURL"

    /// The page to open, with a starting text that names Tether's and macOS's
    /// versions. Nil when the build has no page (the setting is empty or not a web address), which
    /// is when the menu has no Report a Bug… item.
    static func newIssueURL(info: [String: Any], macOSVersion: String = ProcessInfo.processInfo.operatingSystemVersionString) -> URL? {
        guard let text = (info[infoKey] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !text.isEmpty,
              var components = URLComponents(string: text),
              components.scheme == "https",
              components.host?.isEmpty == false
        else { return nil }
        let version = info["CFBundleShortVersionString"] as? String ?? "unknown"
        let build = info["CFBundleVersion"] as? String ?? "unknown"
        let body = """
            **Tether:** \(version) (\(build))
            **macOS:** \(macOSVersion)

            ## What happened

            ## What you expected

            ## Diagnostics

            Attach the file Tether showed in Finder (drag it into this box). It has Tether's settings, logs and crash reports with names, your user name, your home folder, serial numbers and device identifiers removed. Tether sent nothing.
            """
        var items = components.queryItems ?? []
        items.append(URLQueryItem(name: "body", value: body))
        components.queryItems = items
        return components.url
    }

    /// The page for the running app.
    static var liveURL: URL? { newIssueURL(info: Bundle.main.infoDictionary ?? [:]) }
}
