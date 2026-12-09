import AppKit
import SwiftUI
import TetherCore
import TetherTheme

/// Shows the approval at the front of the queue in its own floating panel, so it appears even
/// when the main window is closed.
@MainActor
final class ApprovalPanelController: NSObject, NSWindowDelegate {
    private let center: ApprovalCenter
    private let deviceName: (DeviceID) -> String?
    private var panel: NSPanel?

    init(center: ApprovalCenter, deviceName: @escaping (DeviceID) -> String?) {
        self.center = center
        self.deviceName = deviceName
    }

    func present(_ request: ApprovalRequest?) {
        guard request != nil else {
            panel?.orderOut(nil)
            return
        }
        let panel = panel ?? makePanel()
        self.panel = panel
        // Size from the content once per request; letting the hosting view drive the window
        // size feeds back through the titlebar's safe area and loops Auto Layout.
        if let view = panel.contentView {
            view.layoutSubtreeIfNeeded()
            panel.setContentSize(view.fittingSize)
        }
        if !panel.isVisible { panel.center() }
        // Above other apps' windows without activating Tether or taking the keyboard from what
        // the person is doing; a click on the panel answers it without activating the app.
        panel.orderFrontRegardless()
    }

    private func makePanel() -> NSPanel {
        let view = ApprovalView(center: center, deviceName: deviceName)
        let root = AppDelegate.themes.map { AnyView(view.tetherTheme($0, tintsControls: false)) } ?? AnyView(view)
        let hosting = NSHostingController(rootView: root)
        hosting.sizingOptions = []
        // Non-activating from the start: the style cannot be added reliably after creation.
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 460, height: 160),
            styleMask: [.titled, .closable, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        panel.contentViewController = hosting
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.titleVisibility = .hidden
        panel.titlebarAppearsTransparent = true
        panel.isMovableByWindowBackground = true
        panel.level = .floating
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.title = "Agent Request"
        panel.delegate = self
        return panel
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        // Closing the prompt is an answer too.
        center.resolveCurrent(with: .deny)
        return center.current == nil
    }
}

struct ApprovalView: View {
    let center: ApprovalCenter
    let deviceName: (DeviceID) -> String?

    var body: some View {
        if let request = center.current {
            // A card per request, so the "Don't ask again" box starts unticked for each one.
            ApprovalCard(
                request: request,
                pendingCount: center.pendingCount,
                canDontAskAgain: center.policy.canDontAskAgain(request),
                canAlwaysAllow: center.policy.canAlwaysAllow(request),
                deviceName: deviceName,
                answer: { decision, dontAskAgain in
                    center.resolveCurrent(with: decision, dontAskAgain: dontAskAgain)
                }
            )
            .id(request.id)
        } else {
            Color.clear.frame(width: 460, height: 1)
        }
    }
}

/// One question: what the agent wants, and the buttons. A request that erases data says "Asked
/// every time". One the person may stop being asked about shows "Don't ask again" at the bottom
/// left instead of the Allow menu; with an agent that has not said who it is there is nothing to
/// save the choice for, so the box is left out.
struct ApprovalCard: View {
    let request: ApprovalRequest
    let pendingCount: Int
    let canDontAskAgain: Bool
    let canAlwaysAllow: Bool
    let deviceName: (DeviceID) -> String?
    let answer: (ApprovalDecision, _ dontAskAgain: Bool) -> Void

    @State private var dontAskAgain = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "hand.raised.fill")
                    .font(.system(size: 26))
                    .foregroundStyle(.theme.accent)
                    .frame(width: 34)
                VStack(alignment: .leading, spacing: 6) {
                    Text(request.title)
                        .font(.headline)
                        .fixedSize(horizontal: false, vertical: true)
                    if let detail = request.detail {
                        Text(detail)
                            .foregroundStyle(.theme.secondaryText)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    requester
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .padding(.top, 2)
                }
            }
            HStack {
                leading
                Spacer()
                Button("Deny", role: .cancel) { answer(.deny, false) }
                    .keyboardShortcut(.cancelAction)
                // An action asked every time has nothing to remember for the session.
                if !request.askedEveryTime {
                    Menu("Allow") {
                        Button("For This Session") { answer(.allowForSession, false) }
                        if canAlwaysAllow {
                            Button("Always for \(request.client.name)") { answer(.allowAlways, false) }
                        }
                    }
                    .menuStyle(.button)
                    .fixedSize()
                }
                Button("Allow Once") { answer(.allowOnce, dontAskAgain && canDontAskAgain) }
                    .buttonStyle(.themeProminent)
            }
            .controlSize(.large)
        }
        .padding([.horizontal, .bottom], 20)
        .padding(.top, 4)
        .frame(width: 460)
    }

    /// Bottom left: the box, "Asked every time", or how many more are waiting.
    @ViewBuilder
    private var leading: some View {
        if canDontAskAgain {
            Toggle("Don\u{2019}t ask again", isOn: $dontAskAgain)
                .toggleStyle(.checkbox)
                .controlSize(.regular)
                .help("Tether won\u{2019}t ask before \(request.client.name) does this again. Undo it in Settings \u{25B8} Safety.")
        } else if pendingCount > 1 {
            Text("\(pendingCount - 1) more waiting")
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
        } else if request.erasesData {
            Text("Asked every time")
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
                .help("Tether always asks before an agent erases data. Allowing it once does not allow the next time.")
        } else if request.askedEveryTime, !request.canStopAsking {
            Text("Asked every time")
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
                .help("Tether asks every time for this and never saves the answer. Only tether headless --allow naming \(request.tool) skips the question, for that run.")
        } else if request.askedEveryTime {
            Text("Asked every time")
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
                .help("Tether asks every time for this. Don\u{2019}t ask again is not offered because this agent has not said who it is.")
        }
    }

    private var requester: Text {
        var parts = ["\(request.client.name) \u{00B7} \(request.tool)"]
        if let id = request.deviceID {
            parts.append(deviceName(id) ?? id.rawValue)
        }
        // The count shares the line with the box, which takes its place at the bottom left.
        if canDontAskAgain, pendingCount > 1 {
            parts.append("\(pendingCount - 1) more waiting")
        }
        return Text(parts.joined(separator: " \u{00B7} "))
    }
}
