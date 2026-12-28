import AppKit
import SwiftUI
import TetherCore

/// Tether ▸ About Tether: the system's About window, with a line under the version that names the
/// license and links to the project's repository ("Star on GitHub").
///
/// The address comes from Info.plist (`TETHER_REPOSITORY_URL` in Project.swift), so a fork links
/// to itself; a build without one shows the license line alone.
enum AboutPanel {
    /// The Info.plist key holding the repository's address.
    static let infoKey = "TetherRepositoryURL"

    static let licenseLine = "Free software under the GNU General Public License, version 3."
    static let linkTitle = "Star on GitHub"

    /// The repository's page. Nil when the setting is empty or not a web address.
    static func repositoryURL(info: [String: Any]) -> URL? {
        guard let text = (info[infoKey] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !text.isEmpty,
              let components = URLComponents(string: text),
              components.scheme == "https",
              components.host?.isEmpty == false
        else { return nil }
        return components.url
    }

    /// What the About window shows under the version: the license, then the link when there is
    /// a repository to link to.
    static func credits(repository: URL?) -> NSAttributedString {
        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = .center
        paragraph.paragraphSpacing = 4
        let base: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize),
            .foregroundColor: NSColor.secondaryLabelColor,
            .paragraphStyle: paragraph,
        ]
        let credits = NSMutableAttributedString(string: licenseLine, attributes: base)
        if let repository {
            var link = base
            link[.link] = repository
            credits.append(NSAttributedString(string: "\n", attributes: base))
            credits.append(NSAttributedString(string: linkTitle, attributes: link))
        }
        return credits
    }

    /// The options for the running app's About window.
    static func options(info: [String: Any] = Bundle.main.infoDictionary ?? [:]) -> [NSApplication.AboutPanelOptionKey: Any] {
        var options: [NSApplication.AboutPanelOptionKey: Any] = [
            .credits: credits(repository: repositoryURL(info: info))
        ]
        let identity = TetherIdentity.resolving(info["CFBundleIdentifier"] as? String)
        if identity.isNightly {
            options[.applicationName] = identity.displayName
            if let version = info["CFBundleShortVersionString"] as? String,
               let build = info["CFBundleVersion"] as? String {
                options[.applicationVersion] = "\(version)-nightly.\(build)"
                options[.version] = ""
            }
        }
        return options
    }
}

/// Replaces the About item so the window carries `AboutPanel`'s line.
struct AboutCommands: Commands {
    var body: some Commands {
        CommandGroup(replacing: .appInfo) {
            Button("About \(Tether.identity.displayName)") {
                NSApplication.shared.orderFrontStandardAboutPanel(options: AboutPanel.options())
            }
        }
    }
}
